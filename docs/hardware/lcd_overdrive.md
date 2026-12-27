# LCD overdrive

This setting applies only to your laptop's built-in screen through Acer firmware. It doesn't affect HDMI, DisplayPort, USB-C, or other external monitors.

In **Settings**, the **LCD Overdrive** switch appears above **USB Power-Off Charging**. It stays disabled until PreySense reads a valid state from your laptop. If a change fails or doesn't stick, the switch disables itself until you reopen **Settings**. Opening **Settings** never changes overdrive, and PreySense doesn't save or force this setting at startup.

Under the hood, `TryGetLcdOverdrive` keeps "unavailable" separate from "off", and `GetLcdOverdrive` throws when no valid state exists. Writes require a readable state and matching readback, and selecting the already-active state does nothing.

In the inspected BIOS 1.26 firmware, `GetGamingProfile` (WMI method 3, input 0)
places overdrive in output byte six, bits 48–55. Values 0 and 1 are accepted;
FF denotes unsupported in the inspected backend, and other values are treated as
unknown. `SetGamingProfile` (method 1) selects overdrive with input mask 0x10,
using input byte six for its value: 0x1000000000010 on, 0x10 off.

Evidence: A01WMISmmCallback RVAs BAB4–BBF6 read profile selectors and place ODM
selector 6 at output byte six (BBD0–BBD3); B931–B94A writes that selector from
input byte six. A01ODMSmmServiceDriver 29D0–2A19 reads selector 6, returning FF
when EC-mapped AEA is at least 2; otherwise it calls the panel accessor with
index 0D. Setter 4420–45C7 handles selector 6 via the corresponding accessor and
platform state. The inspected image alone does not establish support for every
Acer panel, every firmware revision or a replacement internal panel.

Readback confirms firmware-reported state, not a measured pixel response-time
change. No hardware command was executed while implementing or testing this
change; tests use a simulated command transport.
