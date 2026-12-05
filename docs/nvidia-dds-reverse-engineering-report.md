# NVIDIA DDS, Internal Panel & Refresh-Rate Reverse-Engineering Report

**Target Hardware & Driver:** Predator PHN16S-71, NVIDIA GeForce RTX 5070 Ti, Driver `32.0.16.2147` (621.47), NVIDIA App `nvcpl.dll` `8.17.15.5527`
**Analysis Method:** Non-disruptive static analysis and Ghidra 12.1.4 decompilation via Reverse Engineer Anything (REA), plus static inspection of PreySense (`1e372c8`).

---

## 1. Analyzed Driver Components

| Component | Path / Version | Role | REA Evidence |
| --- | --- | --- | --- |
| `nvapi64.dll` | `C:\Windows\System32\nvapi64.dll` (`32.0.16.2147`, `sha256:19880d6d...`) | Thin loader stub exporting only `nvapi_Direct_GetMethod` (`0x18000a1d0`) and `nvapi_QueryInterface` (`0x18000a410`); resolves DriverStore path via `D3DKMTEnumAdapters2`/`D3DKMTQueryAdapterInfo` (`FUN_18000a1e0` at `0x18000a1e0`) | `ev_a849aee9...`, `ev_0e060a42...`, `ev_66205626...` |
| `nvapi64_impl.dll` | `DriverStore\...\nvapi64_impl.dll` (`sha256:ef1299ce...`) | Implements `NvAPI_Initialize` (`0x1800c2230`), `NvAPI_Unload` (`0x1800c2770`), and PCF bank access (`0xB78734AB` -> `0x180069ce0`) | `ev_00141cc6...`, `ev_eb198f69...`, `ev_443770af...`, `ev_2469defc...` |
| `nvcpl.dll` | `C:\Program Files\NVIDIA Corporation\NVIDIA App\NvCpl\nvcpl.dll` (`8.17.15.5527`, `sha256:a7703de4...`) | Implements `NvCplApi*` (`UxdApi/NvCplApi.cpp`, `ShimEntry.cpp`, `UxdClient.cpp`) over UXDriver `Apartment` (`DAT_64816eb0`) and `UxdClient` (`DAT_64817490`) | `ev_c6662f31...`, `ev_b7db895d...` |
| `NvXDCore.dll` | `DriverStore\...\Display.NvContainer\plugins\LocalSystem\NvXDCore.dll` | Display Container UXDriver core (`IsDdsSystem`, `GetDDSEventHandler`, `D3DKMT*`) | Static inspection |

---

## 2. NVIDIA's DDS Protocol (`nvcpl.dll`) vs PreySense

### 2.1 Call Sequence & Internal Structures

1. **Initialization (`NvCplApiInit` `0x64052200`, `ev_b7db895d...`):**
   - Refcounts `DAT_64816eb8` (`FUN_64077e30`, creates `Apartment`) and `DAT_64816ec0` (`FUN_6407b4b0`, creates `UxdClient` `DAT_64817490`, calls `SetWriteThrough` on 80 settings, registers pipeline interfaces `DAT_64816ec8`/`DAT_64816ec4`).
   - `NvCplApiMuxdInitialize` (`0x6406bcf0`) / `NvCplApiMuxdClose` (`0x6406beb0`) manage a separate `Muxd` refcount (`DAT_64816ebc`).
2. **Status & Active Route (`NvCplApiGetInfo(0x17, ...)` `0x64053a60`, `ev_07acc527...` -> `FUN_642de360`, `ev_99c3bfdb...`):**
   - `FUN_643be234` (`0x643be234`, `ev_d49ff8e0...`) enumerates GPUs (`0`) and Displays (`1`), fetches each display's `DisplayMux` vector (`FUN_642a1d98`), and reads properties `0x7d0002` (`IsInternal`), `0x7d0003` (`IsAutomatic`), `0x7d0001` (`DisplayMuxState` via `FUN_64309e38`), and `0x7f0001` (`KmdResponse` via `FUN_6430a6e4`).
   - **16-byte output layout (`FUN_642de360`):** `+0x00` `IsSupported` (`byte`), `+0x01` `IsAutomatic` (`byte`), `+0x04` `MuxState` (`uint32`: `1=Optimus`, `2=dGPU`), `+0x08` `KmdResponse` (`uint32`), `+0x0c` `SrType` (`uint32` from `DAT_64816f44`; forced to `3` when `DAT_64816f44 != 1` and `HKLM\...\EnableVesaPsr == 0`).
   - **Driver quirk:** `NvCplApiGetInfo(0x17)` zeros only 8 bytes and ignores `pSize`, while `FUN_642de360` writes 16 bytes (safe in `NvidiaDdsService.cs`, which allocates 16 bytes).
3. **Blocker Detection (`0x333` & `0x335`, `FUN_6430fc40` `ev_01710971...`):**
   - `0x333` (`NVCPLAPI_SETTINGS_DDS_BLOCKING_APPS_PRESENT`) -> 1-byte boolean; `0x335` (`NVCPLAPI_SETTINGS_DDS_BLOCKING_APPS_LIST`) -> list freed via `FreeDdsBlockingAppsList` (`0x642e56f0`).
   - Both dispatch to `OptimusUtil::GetBlockingAppsOptimized` (`0x643bb854`, `ev_fa0ae141...`) or `GetBlockingAppsInternal` (`0x643bcfbc`, `ev_2d493476...`) depending on `HKLM\...\BlockingAppsOptimized` (default `1`).
   - **Confirmed behavior:** Pure user-mode `EnumProcesses` -> `OpenProcess(0x410)` -> `QueryFullProcessImageNameA` -> `EnumProcessModulesEx(..., 3)` -> `GetModuleFileNameExW` scan. It flags processes loading `d3d9on12.dll`, or `d3d9.dll` without `d3d10.dll`/`d3d11.dll`/`d3d12.dll`. It does **not** query KMD for NVAPI/NVML/RM/PCF handles or DX11/DX12 contexts.
4. **Validation (`MuxSwitchSanityCheck` `FUN_642f957c`, `ev_f886773f...`):**
   - Rejects `isAutomatic != 0 && muxState == 2` when `curIsAuto == isAutomatic` (`NVRESULT = 8`), checks capability `0x20032`, and rejects active `KmdResponse` transitions (`1`, `3`, `4`, `6` -> `NVRESULT = 5`).
5. **Mode Set & Commit (`NvCplApiSetSetting` `0x640515e0` -> `NvCplApiExecute` `0x64051dc0`):**
   - Requires `target == 1`, setting `0x332` (`NVCPLAPI_SETTINGS_DDS_INTERNAL_MUX_STATE`, 16-byte `NVCPLAPI_DDSState`).
   - `NvCplApiExecute(param_1, param_2, param_3)` ignores `param_1`/`param_2` and passes `param_3` (`-1` = `NVCPLAPI_SETTING_ALL`) to `ShimEntry::ExecuteSettings` (`FUN_6407d100`), calling `UxdClient::Commit` (`FUN_64402978`).
6. **Release (`NvCplApiClose` `0x64059cd0` -> `FUN_6407b740`):**
   - Decrements `DAT_64816ec0` (returns `3` if already 0); frees `DAT_64817490` and pipeline interfaces at 0.

### 2.2 Comparison Against `NvidiaDdsService.cs`

- **Aligned:** `OpenSessionLocked`, 16-byte `NativeDdsStatusInfo` layout, `0x333` query (`target=1`), `0x332` 16-byte set, `NvCplApiExecute(0x10000, 0, -1)` (`-1` in `param_3`), and `CloseSessionLocked` + `FreeLibrary` in `finally`.
- **Identified Gaps:**
  1. The status-read diagnostic classifies `1`, `3`, `7`, `8` and `9`. Raw `5` stays unclassified there. The observed DDS sanity-check rejection is on the set path and does not establish a meaning for `GetInfo(0x17)`.
  2. `DdsStatus.Matches(DdsDisplayMode.Automatic)` checks `KmdResponse == 0 && ActiveMux != Unknown && IsAutomatic` without requiring `ActiveMux == Optimus`. When switching `Advanced Optimus -> Auto`, DDS can report `Automatic` before the physical MUX and WDDM display route finish returning to the iGPU.

---

## 3. Confirmed Root Causes vs Hypotheses

### 3.1 Refresh-Rate Dropdown Behavior After MUX Transitions

- **Confirmed Root Cause 1 (7 rates vs 3 rates on `PHN16S-71`):** `EnumDisplaySettings` queries whichever WDDM driver currently owns the internal panel's `\\.\DISPLAYn` source. Intel iGPU exposes 7 rates (`240, 165, 144, 120, 100, 75, 60 Hz`), whereas the NVIDIA dGPU route exposes 3 native modes (`240, 120, 100 Hz`). When `Advanced Optimus -> Auto` returns while `ActiveMux` is still transitioning off `dGPU`, `ReadRefreshRateOptionsWithRetry()` breaks immediately on attempt 1 because `240 Hz` is already present in `[100, 120, 240]`, freezing the 3-rate list until a subsequent `WM_DISPLAYCHANGE`.
- **Confirmed Root Cause 2 (Dropped `WM_DISPLAYCHANGE` during `_gpuSwitchInProgress`):** `RefreshDisplayAndDdsStateAsync()` silently returned when `_gpuSwitchInProgress != 0`, dropping late Windows display-change notifications if the OS finished settling after the switch lock released. *(Fixed via `_pendingDisplayRefreshAfterSwitch` flush in `MainViewModel.Display.cs` / `MainViewModel.Gpu.cs`.)*
- **Confirmed Intentional Guard (`InternalDisplay.SelectInternalAlias`):** Rejecting internal-panel alias resolution when an unrelated active path lacks a readable EDID (`GpuDisplayStateTests.cs:46`) prevents misidentifying an external monitor as the built-in panel.

### 3.2 Advanced Optimus Return Blockers (#95)

- **Confirmed:** PreySense queries `0x333` (`SettingIdBlockingApps`) on demand, sets `RenderOptions.ProcessRenderMode = RenderMode.SoftwareOnly`, uses ETW/GDI for the overlay, and closes the operation-scoped `nvcpl.dll` session. The blocker response covers the observed user-mode scan.
- **Confirmed Code Observation:** `ShouldDeferDdsProbeDuringGameExit` (`MainViewModel.Display.cs`) only defers `nvcpl.dll` probes for tracked games (`_awaitingDisplayReturnAfterGameExit != 0`), so exiting an untracked 3D app still triggers `RefreshDisplayAndDdsStateAsync` 300 ms after `WM_DISPLAYCHANGE`.
- **Remaining Unknown (Unverified):** `WindowsRawRmSession.cs` retains process-wide `NvAPI_Initialize` (`nvapi64_impl.dll`) without `NvAPI_Unload` and calls PCF `acquire(1)` without a matching release. Whether `nvlddmkm.sys` (not decompiled) ever defers automatic display return due to an open `NvAPI_Initialize` / RM handle—versus only active D3D/DXGI/CUDA/NVENC/display contexts—remains unverified without controlled live comparison when not gaming.

### 3.3 Handoff validation

- Publishing the deferred display notification and clearing the switch flag share the display debounce lock. DDS and iGPU Only already use the same completion routine in their `finally` paths. A read generation independently prevents overlapping passive display reads from publishing out of order.
- Focused automated coverage passed (67 tests), including replay of a display notification deferred during a switch and rejection of an older snapshot after a newer refresh completes. A manual PHN16S-71 route test observed NVIDIA at 240 Hz (100/120/240 Hz available) and Intel at 240 Hz (60/75/100/120/144/165/240 Hz available), then restored the original Automatic selection.
- Local DLL entry points and matching initialization references do not establish who owns the relevant kernel resources during automatic switching. The Phase A resource lifetimes are preserved. The earlier isolated [PCF SET/CLEAR experiment](gpu-power-capability-test.md) demonstrated accepted writes from measured D3 and verified restoration after wake. It did not test display ownership.

### 3.4 Automatic route comparison on PHN16S-71

Steel Nomad Light confirmed NVIDIA activation in every condition. The candidate used a disposable configuration with the overlay disabled. Windows CCD and GDI reported the internal route and available modes independently of DDS probes.

| Condition | Time to NVIDIA | Return after 3DMark command exit |
| --- | --- | --- |
| PreySense closed | 5.5 s | 10.3 s |
| Candidate in the tray | 5.0 s | 10.8 s |
| Candidate Dashboard held visible with capture-session auto-hide suppression | 5.4 s | Still NVIDIA at the 40 s observation limit. Intel was observed after graceful application exit. |
| Isolated read-only process retaining a qualified RawRM/PCF session, PreySense closed | 5.1 s | 12.0 s while the process still held the session |

In the tray and retained-session runs the available list returned from 100/120/240 Hz to 60/75/100/120/144/165/240 Hz. The Windows power property reported D0 around the sampled transitions. Display return and device sleep are separate checks. A retained qualified session by itself did not block the return on this unit. The visible-dashboard experiment used capture-session suppression to maintain the condition, and the result does not identify which resource or operation held the route.

On the affected PHN16-73, collect the internal route and rates before launch, after workload exit and after minimizing or quitting PreySense, together with selected DDS mode, return timing and whether the overlay or GPU tuning is active. An empty blocker list does not establish that the driver has released all resources relevant to display switching.

### 3.5 Final physical validation on PHN16S-71

- With capture suppression active, Steel Nomad Light moved the internal panel to NVIDIA after 5.0 seconds. The route remained NVIDIA 20 seconds after workload exit even though the Dashboard had lost foreground focus. Windows then confirmed native minimization (`IsIconic` changed from false to true) with the same PreySense PID still alive. The route remained NVIDIA through the 40-second post-exit limit, approximately 20 seconds after minimization. This test did not establish minimization as a workaround. Capture suppression bypasses the usual WPF hide, so native minimization did not independently remove visibility-driven telemetry demand. Rendering and telemetry were not isolated.
- In the normal Dashboard control, the Dashboard was visible at launch and auto-hid by the 0.57-second sample, before NVIDIA acquired the panel at 5.56 seconds. The route still did not return to Intel within 40 seconds of workload exit. The failure therefore also occurred without capture suppression. These two runs do not establish continued window visibility as a necessary condition or identify the blocking resource. The earlier successful tray and retained-session results still apply to those runs.
- An immediate tray follow-up started before Intel had reacquired the panel and was excluded as a route comparison. Windows reported D0 throughout its 90-second tray sample. Windows canceled elevation for the clean-baseline follow-up, so natural tray D3, the actual Dashboard dropdown after automatic return, and iGPU Only → Automatic remain unverified in this pass. The earlier tray run independently confirmed the seven Intel rates through GDI.
- The candidate exited gracefully. The original configuration matched byte-for-byte, and final readback confirmed DDS Automatic with Intel driving the internal panel at 240 Hz and the NVIDIA adapter enabled.
- The configured REA launch command returned MCP identity 7.0.0, and the live Codex tool call was served with the same launch configuration. Ghidra 12.2 and the configured 16 GB GUI and headless heaps were preserved.
