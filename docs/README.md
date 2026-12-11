# PreySense technical documentation

Product overview: [root README](../README.md).

| Document | Contents |
|---|---|
| [App map](../App%20map.md) | Find each WPF view, its behavior, hardware service, and tests |
| [Driver tuning](driver_tuning.md) | PreySenseDriver enablement, calibration, GPU power limit (NVAPI/NVPCF), CLI, Apply/Save/Reset |
| [Configuration](configuration_json.md) | `preysense.json` layout and persistence |
| [Engineering references](engineering-references.md) | Upstream references consulted for PreySense work |
| [Performance](performance.md) | Reproducible benchmarks and latest verified results |
| [Localization truncation inventory](localization-truncation-inventory.md) | Long-translation layout risk inventory |
| [Telemetry](telemetry.md) | Overlay sampling, clocks, graphs, missing values |
| [Fans](fan_control.md) | Per-mode Auto / Max / Custom curves |
| [GPU switching](gpu_switching_and_dds.md) | NVIDIA Advanced Optimus and Acer BIOS mux |
| [WMI and services](hardware_wmi_and_services.md) | OEM mode, fan, battery, charging, services |
| [Keyboard and logo RGB](keyboard_rgb_ec.md) | HID lighting and software effects |
| [Lighting devices](lighting_devices.md) | Detected RGB targets and compatibility limits |
| [Display and color](display_and_color.md) | Refresh rate and auto-on-battery |
| [LCD Overdrive](lcd_overdrive.md) | Panel overdrive capability and firmware readback |
| [upcoming](releases/upcoming.md) | Current published baseline and maintenance priorities |
| [Source release notes](releases/) | Notes for versioned builds |
| [v3.3.2](releases/v3.3.2.md) · [v3.3.1](releases/v3.3.1.md) · [v3.3.0](releases/v3.3.0.md) · [v3.2.0](releases/v3.2.0.md) · [v3.1.5](releases/v3.1.5.md) · [v3.1.4](releases/v3.1.4.md) · [v3.1.1](releases/v3.1.1.md) · [v3.1.0](releases/v3.1.0.md) · [v3.0.8](releases/v3.0.8.md) · [v3.0.7](releases/v3.0.7.md) · [v3.0.6](releases/v3.0.6.md) · [v3.0.5](releases/v3.0.5.md) · [v3.0.4](releases/v3.0.4.md) · [v3.0.3](releases/v3.0.3.md) · [v3.0.2](releases/v3.0.2.md) · [v3.0.1](releases/v3.0.1.md) · [v3.0.0](releases/v3.0.0.md) | Earlier release notes |
| [Hardware research toolkit](../tools/hardware-research/USER-GUIDE.md) | Community EC / WMI probe package guide |

Helper scripts used by Settings live in [`scripts/`](scripts/).
