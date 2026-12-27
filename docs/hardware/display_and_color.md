# Display refresh rate and brightness keys

---

## Refresh rate

Because hybrid graphics can change Windows' internal display name (`\\.\DISPLAYn`), PreySense finds the primary screen with `DISPLAY_DEVICE_PRIMARY_DEVICE` and:

1. Lists available modes with `EnumDisplaySettings`.
2. Applies the chosen resolution and refresh rate with `ChangeDisplaySettingsEx(..., CDS_UPDATEREGISTRY)`.
3. Retries without saving to the registry if Windows rejects the registry write.

**Auto:** uses the highest supported refresh rate when plugged in and **60 Hz** on battery. You can also pick any rate manually. Your choice is saved as `Display.AutoRefreshRate` in `preysense.json`.

---

## Brightness keys

The Fn illumination keys change **keyboard RGB brightness** by ±25% (not screen brightness) through HID reports `04 7D FF` / `04 7C FF` and related WMI events.
