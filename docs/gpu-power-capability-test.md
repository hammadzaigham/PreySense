# Read-only GPU power diagnostic for issue #93

Extract the experimental executable into a fresh, writable folder separate from stable PreySense. Use AC power and the same MUX and performance mode where the GPU Power Limit control is unavailable. The NVIDIA GPU must already be awake. If the report says it was asleep, repeat while a normal GPU application is running. The diagnostic respects the Windows GPU power-state check.

Run from PowerShell in that folder.

~~~powershell
.\PreySense-Experimental.exe --diagnose-gpu-power
~~~

Accept the experimental executable's normal Windows elevation prompt. Review and share the resulting `gpu-power-*.json` on [issue #93](https://github.com/hammadzaigham/PreySense/issues/93). This command does not set or clear a GPU cap, change a fan setting, or open the normal app or its configuration.

The result includes adapter binding disposition, runtime session status, PCF Bank 5 GET status and readback, whether the SET entry point exists, and direct NVML constraint status and values. It also records the GPU-scope field API values and PCF Bank 0 telemetry for comparison. It omits adapter instance identifiers and file paths. A present SET entry point indicates discovery only. Write acceptance on the affected hardware remains unverified.

## Alternative bound sources

NVML GPU-scope fields 187 and 188 supply documented minimum and maximum power observations, including per-field status. They are candidates for comparison when the direct constraints call fails. The report retains both values as telemetry until their scope and equivalence to the active PCF write range can be verified. Bank 0 minimum, total and target are firmware observations with different semantics. None establish a validated maximum target for Bank 5. NVPCF device presence is an inventory observation. A separate `nvidia-smi` command does not provide an independently demonstrated bound source. [NVIDIA field values](https://docs.nvidia.com/deploy/nvml-api/latest/api/group__nvmlFieldValueEnums.html) · [NVIDIA device queries](https://docs.nvidia.com/deploy/nvml-api/latest/api/group__nvmlDeviceQueries.html)
