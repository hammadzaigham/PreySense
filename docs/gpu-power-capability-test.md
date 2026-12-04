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

## PHN16S-71 idle power-state isolation

On a Predator PHN16S-71 (BIOS V1.28), a bounded read-only run used Windows' cached device PowerData for the one local NVIDIA display adapter. The observer required four consecutive D3 samples before triggering each operation. The driver calls ran in an isolated worker with PreySense closed, and the observer sampled approximately every 350–500 ms. Before shutdown, a no-operation control produced 24 D3 observations and no D0 observations. The Windows property distinguishes D0 from D3 here. The run did not collect an independent EC VGAF or ETW trace, distinguish D3hot from D3cold, or resolve transitions between samples.

| Operation | Result |
| --- | --- |
| NVML initialize/shutdown | Success. D0 was observed during the operation and remained visible for the observation window. |
| NVAPI initialize | Success. No D0 observed after the call. |
| NVAPI initialize + physical GPU enumeration | Success. No D0 observed after the calls. |
| Existing Raw RM session constructor | Success. D0 was observed in two runs before or shortly after constructor return. This phase did not call PCF acquire or GET. |
| PCF gate/acquire after the initialized worker returned to D3 | Success. The next four samples stayed in D3. |
| PCF V2 Bank 5 GET only, after the separate D3 re-arm | Success. The next sample showed D0, 77 ms after the GET started. The adapter returned to D3 approximately 11 seconds later. |

The first PCF read-only Bank 5 GET and the current NVML qualification path each demonstrated a wake on this host. PCF SET and clear were excluded. Both rely on fresh range and Bank 5 readback verification, so these results support waiting for natural D0 when applying an automatic saved cap. They do not qualify a new transport or extend the result to other GPU or firmware families.

### Awake baseline and D3cold write limit

Using the production qualification read with the adapter already in D0, the PHN16S-71's GeForce RTX 5070 Ti Laptop GPU (driver 621.47) reported an original Bank 5 value of 0 mW and a direct NVML range of 5–180 W. Under elevation, the transport reported that PCF V2 Type 4 Bank 5 runtime control was ready. This was a read-only qualification check.

The Windows power property reports D3 without distinguishing D3hot from D3cold. The existing firmware VGAF evidence identifies the platform's GPU-active state but does not independently measure main-rail power during this experiment. The production writer also requires fresh bounds and Bank 5 verification, and the read-only experiment observed that the requisite Bank 5 GET wakes this GPU. No SET or CLEAR ran. The original policy was never changed. [Windows device low-power states](https://learn.microsoft.com/en-us/windows-hardware/drivers/kernel/device-sleeping-states)


### Isolated Bank 5 SET and CLEAR in measured D3

A separate elevated run on the same PHN16S-71 used the verified awake baseline of 0 mW and 5–180 W, then prepared a 100 W Bank 5 packet using the existing packet validator. PreySense was closed. The observer required four consecutive Windows D3 samples before each isolated command. It recorded the low-power interval before starting an independent, seven-second Windows D3D11 graphics workload on the NVIDIA adapter. The observer could identify D3 but could not distinguish D3hot from D3cold or rule out a brief wake between samples.

| Operation | Driver status | Passive samples before graphics activation | Awake verification |
| --- | --- | --- | --- |
| SET 100 W | 0 | Stayed in D3 until the graphics workload started 7.4 seconds after SET | Bank 5 read 100000 mW. NVML reported an enforced limit of 100 W. |
| CLEAR the verified 100 W override | 0 | Stayed in D3 until the second graphics workload started 6.8 seconds after CLEAR | Bank 5 read 0 mW. The readback matched the original Bank 5 packet outside the override field. |

An earlier attempt could not establish stable D3 with PreySense still running and stopped before writing. In another attempt, the isolated SET returned 0 and all 80 samples remained in D3 for 35 seconds, but the external game launch did not provide a D0 observation. Cleanup readback showed 0 mW, so that attempt did not prove the override took effect. The final run verified both mutations using separate graphics activations. It tested an already prepared and qualified command in the same process. Production still needs fresh qualification and readback, which independently demonstrated a GPU wake on this laptop. Production behavior was unchanged.


A production design would need to qualify the already-awake adapter and its range before preparing a request, then bind that request to the same adapter, driver, power source, Acer mode, profile revision, original policy and owned override. It would need a bounded lifetime and cancellation when any of those inputs become stale. A D3 status-0 result remains pending until the next independently observed D0, when the existing readback can confirm both Bank 5 and the enforced limit. Clearing requires known ownership and the same original policy checks. A stale or unverified operation falls back to the established D0 transaction. This single-host experiment does not yet qualify those ownership and lifecycle conditions, other GPUs or driver versions, nor an asleep preparation path.
