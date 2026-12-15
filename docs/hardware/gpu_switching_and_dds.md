# GPU display switching

The main window uses NVIDIA Dynamic Display Switching for live panel changes. The Acer firmware MUX switches between BIOS dGPU Only and Auto at restart.

---

## Main-window modes

| UI | Code | Who drives the panel | Reboot |
| :--- | :---: | :--- | :---: |
| Auto | 1 | Driver switches on 3D load | No |
| Optimus | 0 | Intel iGPU; dGPU may RTD3 | No |
| dGPU | 2 | NVIDIA dGPU via DDS | No |
| iGPU Only | OS | iGPU; NVIDIA adapter disabled | No |
| dGPU Only | BIOS | Firmware mux; iGPU absent after POST | Yes |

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
