using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.Json;
using System.Threading.Tasks;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;
using PreySense.Rgb;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private async Task SubmitExtendedAfterLegacyAsync(ExtendedLightingRequest request, Task previousWrites)
    {
        await previousWrites.ConfigureAwait(false);
        if (!_disposed) await _extendedLightingWorker!.Submit(new() { [request.DeviceId] = request }).ConfigureAwait(false);
    }

    // Serialize saved-profile reads and hardware writes with editor write-and-save transactions.
    private static readonly object ExtendedLightingWriteGate = new();

    private void ApplyExtendedLightingRequest(ExtendedLightingRequest request)
    {
        if (_disposed || _hw is not IExtendedLightingHardware hardware) return;
        try
        {
            var settings = JsonSerializer.Deserialize<DeviceLightingConfig>(request.SettingsJson)!;
            lock (ExtendedLightingWriteGate)
            {
                var lighting = ConfigurationService.Instance.GetCurrent().Lighting;
                bool isLightBar = request.IsLightBar;
                bool isIndependentSoftware = isLightBar && settings.Enabled && !settings.SyncWithKeyboard
                    && !string.IsNullOrWhiteSpace(settings.SoftwareEffectId);
                bool isSyncedKeyboardSoftware = isLightBar && settings.Enabled && settings.SyncWithKeyboard
                    && IsSoftwareEffectTag(lighting.Keyboard.EffectTag);

                if (!isIndependentSoftware && !isSyncedKeyboardSoftware)
                {
                    if (isLightBar && _hw is ProductionHardwareService prodPre)
                        prodPre.SetAuxiliarySinkExternal(request.DeviceId);

                    var hardwareSettings = settings.Enabled && settings.SyncWithKeyboard
                        ? (isLightBar ? BuildSyncedLightBarSettings(lighting.Keyboard) : BuildSyncedModeKeySettings(lighting.Keyboard))
                        : settings;
                    hardware.ApplyLightingDevice(request.DeviceId, ModeKeyLighting.ResolveForApply(hardwareSettings, ActivePowerMode,
                        lighting.PowerModeColors, lighting.ModeBrightness));
                }

                ConfigurationService.Instance.Update(config =>
                {
                    config.Lighting.Devices[request.DeviceId] = settings;
                    if (request.DisableCoverSync) config.Lighting.Cover.SyncWithKeyboard = false;
                });

                if (isLightBar && _hw is ProductionHardwareService prodPost)
                    prodPost.SyncAuxiliarySinkConfigs(ConfigurationService.Instance.GetCurrent().Lighting);

                if (IsAcerHidLightingDevice(request.DeviceId) && UsesFourZoneKeyboardEditor(hardware.DiscoverLightingDevices()))
                    TryApplyLightingTimeout(lighting.Keyboard.BacklightTimeoutSeconds);
            }
            _dispatcher.BeginInvoke(() => { if (!_disposed && SelectedLightingDevice?.Id == request.DeviceId) LightingDeviceStatus = "Lighting applied and saved."; });
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Extended lighting update failed: {ex}");
            _dispatcher.BeginInvoke(() => { if (!_disposed && SelectedLightingDevice?.Id == request.DeviceId) LightingDeviceStatus = $"Lighting update failed: {ex.Message}"; });
        }
    }

    internal Task FlushExtendedLightingEditsAsync()
    {
        _deviceLightingDebouncer?.Cancel();
        if (!_deviceLightingEditPending) return _deviceLightingSubmissions ?? _extendedLightingWorker?.WhenIdleAsync() ?? Task.CompletedTask;
        _deviceLightingEditPending = false;
        Task submitted = ApplySelectedLightingDeviceAsync();
        return _deviceLightingSubmissions ?? submitted;
    }

    internal Task StopExtendedLightingAsync(bool drainPending = true)
    {
        Task pending = drainPending ? FlushExtendedLightingEditsAsync() : Task.CompletedTask;
        _deviceLightingDebouncer?.Dispose();
        return DrainAsync();
        async Task DrainAsync()
        {
            await pending.ConfigureAwait(false);
            if (_extendedLightingWorker != null) await _extendedLightingWorker.StopAsync(drainPending).ConfigureAwait(false);
        }
    }

    private async Task RestoreExtendedLightingAfterAsync(Task keyboardStartup)
    {
        try
        {
            await keyboardStartup.ConfigureAwait(false);
            if (_disposed || _hw is not IExtendedLightingHardware hardware) return;
            bool wroteSharedHid = await Task.Run(() =>
            {
                var devices = hardware.DiscoverLightingDevices();
                lock (ExtendedLightingWriteGate)
                {
                    var lighting = ConfigurationService.Instance.GetCurrent().Lighting;
                    var profiles = lighting.Devices;
                    bool useLegacyEditors = !devices.Any(device => device.HasNamedKeys);
                    bool wroteAcerHid = false;
                    foreach (var device in devices.OrderByDescending(device => device.Kind == "Keyboard"))
                    {
                        if (_disposed) return false;
                        // The four-zone editor owns this keyboard through Lighting.Keyboard. An old
                        // device profile must not overwrite the settings just restored by that path.
                        if (ShouldSkipDeviceForLegacyEditor(device, useLegacyEditors, lighting.Cover)) continue;
                        var settings = profiles.TryGetValue(device.Id, out var saved)
                            ? saved
                            : new DeviceLightingConfig
                            {
                                Brightness = device.Kind == "Keyboard" ? lighting.Keyboard.Brightness : 100
                            };
                        if (device.IsLightBar && settings.Enabled && !settings.SyncWithKeyboard
                            && !string.IsNullOrWhiteSpace(settings.SoftwareEffectId))
                        {
                            continue;
                        }
                        if (device.IsLightBar && settings.Enabled && settings.SyncWithKeyboard
                            && IsSoftwareEffectTag(lighting.Keyboard.EffectTag))
                        {
                            continue;
                        }
                        try
                        {
                            if (settings.Enabled && settings.SyncWithKeyboard && (device.IsModeKey || device.IsCoverLogo || device.IsLightBar))
                            {
                                settings = device.IsLightBar
                                    ? BuildSyncedLightBarSettings(lighting.Keyboard)
                                    : BuildSyncedModeKeySettings(lighting.Keyboard);
                            }
                            hardware.ApplyLightingDevice(device.Id, ModeKeyLighting.ResolveForApply(settings, ActivePowerMode, lighting.PowerModeColors, lighting.ModeBrightness));
                            wroteAcerHid |= IsAcerHidLightingDevice(device.Id);
                        }
                        catch (Exception ex) { AppLogger.Log($"Saved device lighting unavailable ({device.Name}): {ex.Message}"); }
                    }
                    return wroteAcerHid && useLegacyEditors && HasFourZoneKeyboard(devices);
                }
            }).ConfigureAwait(false);
            if (wroteSharedHid) await QueueLighting(LightingWork.Timeout).ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            AppLogger.Error($"Could not restore saved device lighting: {ex}");
        }
    }

    /// <summary>Firmware can overwrite any LED during a mode transition, even when the desired color is unchanged.</summary>
    private int _modeLightingRestoreRevision;

    private void ScheduleHotkeyLightingRestoreAfterModeSwitch()
    {
        if (_disposed || _dispatcher == null) return;
        int revision = System.Threading.Interlocked.Increment(ref _modeLightingRestoreRevision);
        _ = Task.Run(async () =>
        {
            try
            {
                await Task.Delay(ModeKeyLighting.EcModeTransitionDelay).ConfigureAwait(false);
                if (_disposed || revision != System.Threading.Volatile.Read(ref _modeLightingRestoreRevision)) return;
                await _dispatcher.InvokeAsync(() =>
                {
                    if (_disposed || revision != System.Threading.Volatile.Read(ref _modeLightingRestoreRevision))
                        return Task.CompletedTask;
                    if (_zoneHexColors != null) UpdateKeyboardForMode(ActivePowerMode);
                    return ApplySharedModePaletteAsync(restoreSyncedCover: true);
                }).Task.Unwrap().ConfigureAwait(false);
                if (!_disposed && revision == System.Threading.Volatile.Read(ref _modeLightingRestoreRevision)
                    && ReapplyExtendedModeLighting())
                    await QueueLighting(LightingWork.Timeout).ConfigureAwait(false);
            }
            catch (Exception ex) { AppLogger.Log($"Lighting restore after mode switch failed: {ex.Message}"); }
        });
    }

    private static bool IsAcerHidLightingDevice(string id) => id.StartsWith("acer-hid-", StringComparison.OrdinalIgnoreCase);

    private bool UsesFourZoneKeyboardEditor(IReadOnlyList<LightingDeviceInfo> devices) =>
        !devices.Any(device => device.EditorKind == LightingEditorKind.PerKeyKeyboard) && HasFourZoneKeyboard(devices);

    private bool HasFourZoneKeyboard(IReadOnlyList<LightingDeviceInfo> devices) =>
        devices.Any(device => device.EditorKind == LightingEditorKind.FourZoneKeyboard) && _hw.IsRgbAvailable;

    private bool ShouldSkipDeviceForLegacyEditor(LightingDeviceInfo device, bool useLegacyEditors, CoverLightingConfig cover) =>
        (useLegacyEditors && device.EditorKind == LightingEditorKind.FourZoneKeyboard && _hw.IsRgbAvailable)
        || (device.Kind == "Keyboard" && IsSoftwareEffectTag(ConfigurationService.Instance.GetCurrent().Lighting.Keyboard.EffectTag))
        || (device.IsCoverLogo && _hw.IsCoverLightingAvailable
            && (useLegacyEditors || (cover.SyncWithKeyboard && IsAcerHidLightingDevice(device.Id)
                && device.Id.EndsWith("-83", StringComparison.OrdinalIgnoreCase))));

    // Returns true if an Acer HID write can affect the four-zone keyboard's timeout.
    internal bool ReapplyExtendedModeLighting(bool includeOtherHotkeyProfiles = true)
    {
        if (_disposed || _hw is not IExtendedLightingHardware hardware) return false;
        lock (ExtendedLightingWriteGate)
        {
            var lighting = ConfigurationService.Instance.GetCurrent().Lighting;
            var devices = hardware.DiscoverLightingDevices();
            bool useLegacyEditors = !devices.Any(device => device.HasNamedKeys);
            bool wroteAcerHid = false;
            foreach (var device in devices)
            {
                if (_disposed) return false;
                // Keep the same single authoritative profile as startup. A stale extended
                // profile must not replace the four-zone or cover editor's current choice.
                if (ShouldSkipDeviceForLegacyEditor(device, useLegacyEditors, lighting.Cover)) continue;
                var settings = lighting.Devices.TryGetValue(device.Id, out var saved) ? saved : new DeviceLightingConfig();
                bool shouldRestore = (settings.Enabled && ModeKeyLighting.IsFollowMode(settings.Mode))
                    || (settings.Enabled && settings.SyncWithKeyboard && (lighting.Keyboard.EffectTag.Equals("MODE", StringComparison.OrdinalIgnoreCase)
                        || lighting.Keyboard.EffectTag.Equals("HW:Mode", StringComparison.OrdinalIgnoreCase)))
                    || (includeOtherHotkeyProfiles && (device.Kind.Equals("Hotkey", StringComparison.OrdinalIgnoreCase) || (settings.Enabled && settings.SyncWithKeyboard)));
                if (!shouldRestore) continue;
                if (device.IsLightBar && settings.Enabled && !settings.SyncWithKeyboard
                    && !string.IsNullOrWhiteSpace(settings.SoftwareEffectId))
                    continue;
                if (device.IsLightBar && settings.Enabled && settings.SyncWithKeyboard
                    && IsSoftwareEffectTag(lighting.Keyboard.EffectTag))
                    continue;
                try
                {
                    var apply = settings.Enabled && settings.SyncWithKeyboard
                        ? (device.IsLightBar ? BuildSyncedLightBarSettings(lighting.Keyboard) : BuildSyncedModeKeySettings(lighting.Keyboard))
                        : settings;
                    // Resolve for every write rather than caching color equality. This also gives
                    // every transport and fake the same explicit current-mode color.
                    hardware.ApplyLightingDevice(device.Id, ModeKeyLighting.ResolveForApply(apply, ActivePowerMode, lighting.PowerModeColors, lighting.ModeBrightness));
                    wroteAcerHid |= IsAcerHidLightingDevice(device.Id);
                }
                catch (Exception ex) { AppLogger.Log($"Lighting restore after mode switch failed ({device.Name}): {ex.Message}"); }
            }
            return wroteAcerHid && useLegacyEditors && HasFourZoneKeyboard(devices);
        }
    }
}
