# GPU display switching

The Dashboard uses **NVIDIA Dynamic Display Switching** for live changes without restarting. The Acer BIOS switch (`dGPU Only` / `Auto`) takes effect after a restart.

---

## Modes in the Dashboard

| Mode | Code | Active graphics | Restart needed? |
| :--- | :---: | :--- | :---: |
| Auto | 1 | Driver switches automatically for 3D apps | No |
| Optimus | 0 | Intel integrated graphics (NVIDIA can sleep) | No |
| dGPU | 2 | NVIDIA GPU via Dynamic Display Switching | No |
| iGPU Only | OS | Intel integrated graphics (NVIDIA disabled) | No |
| dGPU Only | BIOS | NVIDIA GPU only (integrated graphics hidden) | Yes |

## NVIDIA DDS (`nvcpl.dll`)

PreySense calls `NvCplApiInit` / `GetInfo` / `GetSetting` / `SetSetting` / `Execute` from the NVIDIA Control Panel library.

| Id | Use |
| :--- | :--- |
| `0x17` | DDS capability / status bitmask |
| `0x332` | Display mode: 0 Optimus, 1 Automatic, 2 dGPU |
| `0x333` | Apps blocking a switch (open swapchains) |
| `0x10000` | Commit staged settings |

Typical switch is a few seconds. Fullscreen exclusive apps can block it; PreySense can list NVML compute/graphics clients so those processes can be closed.

## Acer BIOS mux (dGPU Only)

Select **dGPU Only** to enter firmware discrete mode. While it is active, select **Auto** and confirm the restart to return to hybrid graphics.

```text
SetGamingMiscSetting( ((predatorMode + 1) << 8) | 0x02 )
  → ACPI WMBH → SMI 0xD0 → NVRAM display-mode byte
  → shutdown /r /t 2
```

Predator Sense `GPU_MODE` is 0 Optimus, 1 NVIDIA GPU only, 2 Automatic. PreySense stores Automatic as 1 and Discrete as 2, so those two are swapped before the call. NVIDIA GPU only is `0x202`. Firmware byte 1 / 2 / 3 is Optimus / NVIDIA GPU only / Automatic. PreySense detects a BIOS discrete boot from Windows adapter state. When the adapter state is inconclusive and DDS has no known selection, an Acer firmware Discrete reading enables the restart path back to Auto.

Insyde Setup NVRAM offset for this display-mode byte on PHN16 / PHN16S-class firmware is `0x50`.
