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
                var targetDevice = request.TargetDevice;
                // A debounced device edit may complete after a gallery selection. Keep the
                // saved hardware preferences without stopping the newer software effect.
                bool softwareOwnsKeyboard = targetDevice?.EditorKind == LightingEditorKind.PerKeyKeyboard
                    && IsSoftwareEffectTag(_lightingEffectTag);
                bool isLightBar = request.IsLightBar;
                bool isIndependentSoftware = isLightBar && settings.Enabled && !settings.SyncWithKeyboard
                    && !string.IsNullOrWhiteSpace(settings.SoftwareEffectId);
                bool isSyncableSecondary = targetDevice is { IsModeKey: true } or { IsCoverLogo: true } or { IsBaseLogo: true } or { IsLightBar: true };
                bool isSyncedKeyboardSoftware = isSyncableSecondary && settings.Enabled && settings.SyncWithKeyboard
                    && IsSoftwareEffectTag(lighting.Keyboard.EffectTag)
                    && _hw is ProductionHardwareService;

                if (!softwareOwnsKeyboard && !isIndependentSoftware && !isSyncedKeyboardSoftware)
                {
                    if (isSyncableSecondary && _hw is ProductionHardwareService prodPre)
                        prodPre.SetAuxiliarySinkExternal(request.DeviceId);

                    var hardwareSettings = settings.Enabled && settings.SyncWithKeyboard && targetDevice is not null
                        ? BuildSyncedDeviceSettings(targetDevice, lighting.Keyboard, request.PerKeyKeyboardModes)
                        : settings;
                    hardware.ApplyLightingDevice(request.DeviceId, ModeKeyLighting.ResolveForApply(hardwareSettings, ActivePowerMode,
                        lighting.PowerModeColors, lighting.ModeBrightness));
                }

                ConfigurationService.Instance.Update(config =>
                {
                    config.Lighting.Devices[request.DeviceId] = settings;
                    if (request.DisableCoverSync) config.Lighting.Cover.SyncWithKeyboard = false;
                });

                if (!softwareOwnsKeyboard && (isSyncableSecondary || targetDevice?.Kind == "Keyboard") && _hw is ProductionHardwareService prodPost)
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

    private volatile string? _lastExtendedKeyboardApplyError;

    private async Task RestoreExtendedLightingAfterAsync(Task keyboardStartup)
    {
        try
        {
            await keyboardStartup.ConfigureAwait(false);
            if (_disposed || _hw is not IExtendedLightingHardware hardware) return;
            _lastExtendedKeyboardApplyError = null;
            bool wroteSharedHid = await Task.Run(() =>
            {
                var devices = hardware.DiscoverLightingDevices();
                lock (ExtendedLightingWriteGate)
                {
                    var lighting = ConfigurationService.Instance.GetCurrent().Lighting;
                    var profiles = lighting.Devices;
                    var perKeyKeyboard = devices.FirstOrDefault(device => device.Kind == "Keyboard" && device.HasNamedKeys);
                    bool useLegacyEditors = perKeyKeyboard is null;
                    bool engineDrivesSoftware = _hw is ProductionHardwareService
                        && IsSoftwareEffectTag(lighting.Keyboard.EffectTag)
                        && lighting.Keyboard.Enabled;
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
                        bool isSyncable = device.IsModeKey || device.IsCoverLogo || device.IsBaseLogo || device.IsLightBar;
                        if (isSyncable && settings.Enabled && settings.SyncWithKeyboard && engineDrivesSoftware)
                        {
                            continue;
                        }
                        try
                        {
                            if (settings.Enabled && settings.SyncWithKeyboard && isSyncable)
                                settings = BuildSyncedDeviceSettings(device, lighting.Keyboard, perKeyKeyboard?.Modes);
                            hardware.ApplyLightingDevice(device.Id, ModeKeyLighting.ResolveForApply(settings, ActivePowerMode, lighting.PowerModeColors, lighting.ModeBrightness));
                            wroteAcerHid |= IsAcerHidLightingDevice(device.Id);
                        }
                        catch (Exception ex)
                        {
                            if (string.Equals(device.Kind, "Keyboard", StringComparison.OrdinalIgnoreCase))
                                _lastExtendedKeyboardApplyError = ex.Message;
                            AppLogger.Log($"Saved device lighting unavailable ({device.Name}): {ex.Message}");
                        }
                    }
                    return wroteAcerHid && useLegacyEditors && HasFourZoneKeyboard(devices);
                }
            }).ConfigureAwait(false);
            if (wroteSharedHid) await QueueLighting(LightingWork.Timeout).ConfigureAwait(false);
        }
        catch (Exception ex)
        {
            _lastExtendedKeyboardApplyError = ex.Message;
            AppLogger.Error($"Could not restore saved device lighting: {ex}");
        }
    }

    /// <summary>Firmware can overwrite any LED during a mode transition, even when the desired color is unchanged.</summary>
    private int _modeLightingRestoreRevision;
    private int _userLightingEditRevision;

    internal IReadOnlyList<TimeSpan> ResumeLightingRecoveryDelays { get; set; } =
        [ModeKeyLighting.EcModeTransitionDelay, TimeSpan.FromMilliseconds(1500), TimeSpan.FromMilliseconds(2500)];

    internal Func<(bool Supported, bool Verified, string Transport, string Detail)>? ResumeLightingVerificationProvider { get; set; }

    internal Task? LastResumeLightingRecoveryTask { get; private set; }

    internal void NoteUserLightingSelectionChanged() =>
        System.Threading.Interlocked.Increment(ref _userLightingEditRevision);

    private bool IsRestoreCurrent(int restoreRevision, int userEditRevision) =>
        !_disposed
        && restoreRevision == System.Threading.Volatile.Read(ref _modeLightingRestoreRevision)
        && userEditRevision == System.Threading.Volatile.Read(ref _userLightingEditRevision);

    private void ReassertResumeLightingTransportState()
    {
        if (_hw is not ProductionHardwareService prodLighting)
            return;
        prodLighting.Wmi.OemLighting.ReassertPlatformEnablement();
        prodLighting.Wmi.ResetKeyboardLightingTransport();
        prodLighting.Wmi.ResetHardwareTimeoutSuppression();
        prodLighting.LightingEngine.InvalidateAllSinks();
        PreySense.Helpers.KeyboardActivity.NoteActivity();
        prodLighting.LightingEngine.WakeFromInput();
    }

    private void VerifyResumeLightingOutcome(
        out string transport,
        out bool pseeSupported,
        out bool pseeVerified,
        out string pseeDetail,
        out string? error)
    {
        error = _lastNonFrameLightingApplyError ?? _lastExtendedKeyboardApplyError;
        if (ResumeLightingVerificationProvider is { } provider)
        {
            var custom = provider();
            pseeSupported = custom.Supported;
            pseeVerified = custom.Verified;
            transport = string.IsNullOrWhiteSpace(custom.Transport) ? "custom" : custom.Transport;
            pseeDetail = string.IsNullOrWhiteSpace(custom.Detail)
                ? (pseeSupported ? (pseeVerified ? "verified" : "unverified") : "N/A")
                : custom.Detail;
            return;
        }

        if (_hw is ProductionHardwareService prod)
        {
            transport = prod.Wmi.DescribeKeyboardLightingTransport();
            var psee = prod.Wmi.VerifyKeyboardPseeReadback();
            pseeSupported = psee.Supported;
            pseeVerified = psee.Verified;
            pseeDetail = psee.Summary;
            bool engineRunning = prod.LightingEngine.IsRunning;
            if (engineRunning && !string.IsNullOrWhiteSpace(prod.LightingEngine.LastError))
                error ??= prod.LightingEngine.LastError;
            else if (!engineRunning && prod.IsRgbAvailable && !prod.Wmi.LastKeyboardWriteSucceeded)
                error ??= "keyboard lighting transport write was not confirmed";
            return;
        }

        transport = _hw.IsRgbAvailable ? "IHardwareService" : "none";
        pseeSupported = false;
        pseeVerified = false;
        pseeDetail = "N/A";
    }

    private void ScheduleHotkeyLightingRestoreAfterModeSwitch(
        bool reapplySavedLightingOnResume = false,
        int? expectedUserEditRevision = null)
    {
        if (_disposed || _dispatcher == null) return;
        int revision = System.Threading.Interlocked.Increment(ref _modeLightingRestoreRevision);
        int userRevision = expectedUserEditRevision ?? System.Threading.Volatile.Read(ref _userLightingEditRevision);
        Task recoveryTask = Task.Run(async () =>
        {
            try
            {
                if (!reapplySavedLightingOnResume)
                {
                    await Task.Delay(ModeKeyLighting.EcModeTransitionDelay).ConfigureAwait(false);
                    if (!IsRestoreCurrent(revision, userRevision)) return;
                    await _dispatcher.InvokeAsync(() =>
                    {
                        if (!IsRestoreCurrent(revision, userRevision))
                            return Task.CompletedTask;
                        if (_zoneHexColors != null) UpdateKeyboardForMode(ActivePowerMode);
                        return ApplySharedModePaletteAsync(restoreSyncedCover: true);
                    }).Task.Unwrap().ConfigureAwait(false);
                    if (IsRestoreCurrent(revision, userRevision) && ReapplyExtendedModeLighting())
                        await QueueLighting(LightingWork.Timeout).ConfigureAwait(false);
                    return;
                }

                var delays = ResumeLightingRecoveryDelays;
                int maxAttempts = delays.Count > 0 ? delays.Count : 1;
                int minConfirmationAttempts = Math.Min(2, maxAttempts);
                for (int attempt = 1; attempt <= maxAttempts; attempt++)
                {
                    TimeSpan delay = delays.Count > 0 ? delays[attempt - 1] : ModeKeyLighting.EcModeTransitionDelay;
                    if (!IsRestoreCurrent(revision, userRevision))
                    {
                        if (!_disposed && userRevision != System.Threading.Volatile.Read(ref _userLightingEditRevision))
                            AppLogger.Info($"Resume lighting recovery cancelled (PID {Environment.ProcessId}, reason=superseded by user lighting selection).");
                        return;
                    }
                    if (delay > TimeSpan.Zero)
                        await Task.Delay(delay).ConfigureAwait(false);
                    if (!IsRestoreCurrent(revision, userRevision))
                    {
                        if (!_disposed && userRevision != System.Threading.Volatile.Read(ref _userLightingEditRevision))
                            AppLogger.Info($"Resume lighting recovery cancelled (PID {Environment.ProcessId}, reason=superseded by user lighting selection).");
                        return;
                    }

                    bool reappliedAll = false;
                    int timeoutSeconds = KbdTimeoutSeconds;
                    ReassertResumeLightingTransportState();
                    await _dispatcher.InvokeAsync(() =>
                    {
                        if (!IsRestoreCurrent(revision, userRevision))
                            return Task.CompletedTask;
                        timeoutSeconds = KbdTimeoutSeconds;
                        if (!string.Equals(_lightingEffectTag, "MODE", StringComparison.OrdinalIgnoreCase)
                            && !string.Equals(_lightingEffectTag, "HW:Mode", StringComparison.OrdinalIgnoreCase)
                            && !(IsPerKeyKeyboard && IsModeKeyFollowMode))
                        {
                            reappliedAll = true;
                            return ApplySavedLightingAsync();
                        }
                        if (_zoneHexColors != null) UpdateKeyboardForMode(ActivePowerMode);
                        return ApplySharedModePaletteAsync(restoreSyncedCover: true);
                    }).Task.Unwrap().ConfigureAwait(false);

                    if (!IsRestoreCurrent(revision, userRevision))
                    {
                        if (!_disposed && userRevision != System.Threading.Volatile.Read(ref _userLightingEditRevision))
                            AppLogger.Info($"Resume lighting recovery cancelled (PID {Environment.ProcessId}, reason=superseded by user lighting selection).");
                        return;
                    }

                    if (!reappliedAll && IsRestoreCurrent(revision, userRevision))
                    {
                        _ = ReapplyExtendedModeLighting();
                        if (IsRestoreCurrent(revision, userRevision))
                            await QueueLighting(LightingWork.Timeout).ConfigureAwait(false);
                    }

                    if (!IsRestoreCurrent(revision, userRevision))
                    {
                        if (!_disposed && userRevision != System.Threading.Volatile.Read(ref _userLightingEditRevision))
                            AppLogger.Info($"Resume lighting recovery cancelled (PID {Environment.ProcessId}, reason=superseded by user lighting selection).");
                        return;
                    }

                    await Task.Run(() =>
                    {
                        try { _hw.SetKbdBacklightTimeoutSeconds(timeoutSeconds); }
                        catch (Exception ex) { AppLogger.Log($"Resume keyboard timeout restore failed: {ex.Message}"); }
                    }).ConfigureAwait(false);

                    if (!IsRestoreCurrent(revision, userRevision))
                        return;

                    if (_hw is ProductionHardwareService prodWait && prodWait.LightingEngine.IsRunning)
                    {
                        VerifyResumeLightingOutcome(out _, out bool sup, out bool ver, out _, out _);
                        if (sup && !ver)
                            await Task.Delay(150).ConfigureAwait(false);
                        if (!IsRestoreCurrent(revision, userRevision))
                            return;
                    }

                    VerifyResumeLightingOutcome(out string transport, out bool pseeSupported, out bool pseeVerified, out string pseeDetail, out string? error);
                    string pseeLog = pseeSupported ? $"{(pseeVerified ? "Verified" : "Failed")} ({pseeDetail})" : "N/A";

                    if (error is null && (!pseeSupported || pseeVerified))
                    {
                        if (attempt >= minConfirmationAttempts)
                        {
                            AppLogger.Info($"Resume lighting recovery succeeded (PID {Environment.ProcessId}, attempt={attempt}/{maxAttempts}, transport={transport}, psee={pseeLog}).");
                            return;
                        }
                        AppLogger.Info($"Resume lighting recovery attempt {attempt}/{maxAttempts} verified (PID {Environment.ProcessId}, transport={transport}, psee={pseeLog}); scheduling delayed confirmation.");
                    }
                    else if (attempt < maxAttempts)
                    {
                        AppLogger.Warn($"Resume lighting recovery attempt {attempt}/{maxAttempts} incomplete (PID {Environment.ProcessId}, transport={transport}, psee={pseeLog}, result={error ?? "unverified"}); retrying.");
                    }
                    else
                    {
                        AppLogger.Warn($"Resume lighting recovery exhausted after {maxAttempts} attempts (PID {Environment.ProcessId}, transport={transport}, psee={pseeLog}, result={error ?? "unverified"}).");
                    }
                }
            }
            catch (Exception ex) { AppLogger.Log($"Lighting restore after mode switch failed: {ex.Message}"); }
        });
        if (reapplySavedLightingOnResume)
            LastResumeLightingRecoveryTask = recoveryTask;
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
            var perKeyKeyboard = devices.FirstOrDefault(device => device.Kind == "Keyboard" && device.HasNamedKeys);
            bool useLegacyEditors = perKeyKeyboard is null;
            bool engineDrivesSoftware = _hw is ProductionHardwareService
                && IsSoftwareEffectTag(lighting.Keyboard.EffectTag)
                && lighting.Keyboard.Enabled;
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
                bool isSyncable = device.IsModeKey || device.IsCoverLogo || device.IsBaseLogo || device.IsLightBar;
                if (isSyncable && settings.Enabled && settings.SyncWithKeyboard && engineDrivesSoftware)
                    continue;
                try
                {
                    var apply = settings.Enabled && settings.SyncWithKeyboard && isSyncable
                        ? BuildSyncedDeviceSettings(device, lighting.Keyboard, perKeyKeyboard?.Modes)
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
