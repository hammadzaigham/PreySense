using System;
using System.Collections.Generic;
using System.Linq;
using System.Management;
using System.Runtime.Versioning;
using System.Threading;
using PreySense.Core.Hardware;
using PreySense.Helpers;

namespace PreySense.Rgb;

internal sealed record EcWmiSchema(
    bool LedMaskAsUInt64 = false,
    bool ZoneColorAsUInt32 = false,
    bool GetBacklightTakesInput = true,
    bool SupportsGetGamingSysInfo = false);

internal readonly record struct EcWmiMethodSignature(
    CimType? InputType,
    bool InputIsArray,
    CimType? OutputType,
    bool OutputIsArray,
    bool HasReturnStatus = false)
{
    public bool HasInput => InputType is not null;
}

/// <summary>Direct WMI EC lighting, gated by SMBIOS declarations and firmware capability replies.</summary>
[SupportedOSPlatform("windows")]
public sealed class AcerEcLightingDevice : IDisposable
{
    internal const int LightbarCommitRounds = 3;
    internal const int LightbarCommitGapMs = 65;

    internal const int BaseLogoSideSelector = -1;
    internal const int CoverLogoSideSelector = -2;

    public readonly record struct PseeVerificationResult(
        bool Supported,
        bool Verified,
        byte? RegisterValue,
        string Summary);

    private static readonly object TransportLock = new();
    private readonly AcerEcLightingCapabilities _capabilities;
    private readonly Action<string, object> _invoke;
    private readonly Func<uint, (bool Success, byte[] Output)>? _getBacklight;
    private readonly Action<int> _sleep;
    private readonly EcWmiSchema _schema;
    private readonly Func<IPhysicalMemoryByteAccess?>? _physicalMemoryProvider;
    private readonly Action<uint>? _invokeSysInfo;
    private readonly Func<string, ulong?>? _readLogo;
    private readonly bool _requiresPseeEnable;
    private readonly Action? _disposeAction;
    private bool _disposed;
    private bool _keyboardInitialized;
    private bool _pseeVerifiedApplied;
    private bool _awaitingKeyboardWrite;
    private bool _awaitingVisibleFrame;
    private bool? _initialPseeWasSet;
    private bool _pseeOwnedByUs;
    private bool _loggedPseeUnavailable;
    private long _nextPseeRetryTick;
    private byte? _lastLogoBehavior;
    public string Id { get; }
    public string Name { get; }
    public bool IsKeyboard => SideSelector == 0;
    public bool IsLogo => SideSelector is BaseLogoSideSelector or CoverLogoSideSelector;
    public bool IsBaseLogo => SideSelector == BaseLogoSideSelector;
    public int SideSelector { get; }
    public int LedCount { get; }

    private AcerEcLightingDevice(string path, AcerEcLightingCapabilities capabilities, int sideSelector, int count,
        EcWmiSchema schema, Func<IPhysicalMemoryByteAccess?>? physicalMemoryProvider, bool requiresPseeEnable,
        bool canReadLogo = false)
        : this(capabilities, sideSelector, count, null, null, null, schema, physicalMemoryProvider, null, requiresPseeEnable)
    {
        var instance = new ManagementObject(path);
        _invoke = (method, value) => InvokeWmi(instance, method, value);
        if (canReadLogo) _readLogo = method => ReadLogo(instance, method);
        _getBacklight = slot => TryInvokeGetBacklight(instance, slot, schema.GetBacklightTakesInput);
        _invokeSysInfo = schema.SupportsGetGamingSysInfo
            ? query => TryInvokeSysInfo(instance, query)
            : null;
        _disposeAction = instance.Dispose;
    }

    internal AcerEcLightingDevice(AcerEcLightingCapabilities capabilities, int sideSelector, int count,
        Action<string, object>? invoke, Action<int>? sleep = null,
        Func<uint, (bool Success, byte[] Output)>? getBacklight = null,
        EcWmiSchema? schema = null,
        Func<IPhysicalMemoryByteAccess?>? physicalMemoryProvider = null,
        Action<uint>? invokeSysInfo = null,
        bool? requiresPseeEnable = null, Func<string, ulong?>? readLogo = null)
    {
        _capabilities = capabilities;
        SideSelector = sideSelector;
        LedCount = count;
        _invoke = invoke ?? ((_, _) => { });
        _getBacklight = getBacklight;
        _sleep = sleep ?? Thread.Sleep;
        _schema = schema ?? new EcWmiSchema();
        _physicalMemoryProvider = physicalMemoryProvider;
        _invokeSysInfo = invokeSysInfo;
        _readLogo = readLogo;
        _requiresPseeEnable = requiresPseeEnable ?? false;
        string target = sideSelector switch
        {
            BaseLogoSideSelector => "BaseLogo",
            CoverLogoSideSelector => "Logo",
            0 => "Keyboard",
            1 => "Front",
            2 => "Left",
            4 => "Right",
            8 => "Rear",
            _ => throw new ArgumentOutOfRangeException(nameof(sideSelector))
        };
        Id = "acer-ec-" + target.ToLowerInvariant();
        Name = sideSelector switch
        {
            BaseLogoSideSelector => "Base Logo",
            CoverLogoSideSelector => "Cover Logo",
            0 => $"Keyboard ({count} zones)",
            _ => target + " lightbar"
        };
    }

    /// <summary>Only reads SMBIOS, WMI method metadata and GetGamingLED/GetGamingLEDBehavior. No lighting writes.</summary>
    public static IReadOnlyList<AcerEcLightingDevice> Discover(out string diagnostic) =>
        Discover(out diagnostic, hasHidTargets: false, hasCoverLogo: false);

    internal static IReadOnlyList<AcerEcLightingDevice> Discover(out string diagnostic, bool hasHidTargets, bool hasCoverLogo)
    {
        var devices = new List<AcerEcLightingDevice>();
        diagnostic = "No EC lighting declared by firmware.";
        try
        {
            AcerEcLightingCapabilities? capabilities = null;
            using (var tables = new ManagementObjectSearcher(@"root\wmi", "SELECT SMBiosData FROM MSSmBios_RawSMBiosTables"))
            using (var rows = tables.Get())
            {
                foreach (ManagementObject row in rows)
                {
                    using (row)
                        if (row["SMBiosData"] is byte[] bytes && AcerEcLightingCapabilities.FromSmbios(bytes) is { } found)
                        { capabilities = found; break; }
                }
            }
            using var metadata = new ManagementClass(@"root\wmi:AcerGamingFunction");
            metadata.Get();
            var signatures = ReadWmiSignatures(metadata);
            EcWmiSchema schema = new();
            bool hasSchema = capabilities is not null && (capabilities.Keyboard || capabilities.Lightbars)
                && TryResolveWmiSchema(signatures, capabilities, out schema);

            bool canProbeEcLogo = !hasHidTargets && SupportsEcLogoWmi(signatures);
            if (!hasSchema && !canProbeEcLogo)
            {
                diagnostic = capabilities is null || (!capabilities.Keyboard && !capabilities.Lightbars)
                    ? "No EC lighting declared by firmware."
                    : "Acer EC lighting method schema is unsupported.";
                return devices;
            }
            using var searcher = new ManagementObjectSearcher(@"root\wmi", "SELECT * FROM AcerGamingFunction");
            using var instances = searcher.Get();
            using var instance = instances.Cast<ManagementObject>().FirstOrDefault();
            if (instance is null) { diagnostic = "Acer gaming WMI instance is unavailable."; return devices; }
            string path = instance.Path.Path;
            bool requiresPsee = AcerEcLightingProtocol.RequiresPseeEcEnable(AcerModel.ProductName, AcerModel.BoardProduct);
            bool logoRequiresPsee = canProbeEcLogo && AcerEcLightingProtocol.RequiresLogoPsee(AcerModel.ProductName, AcerModel.BoardProduct);
            Func<IPhysicalMemoryByteAccess?>? physicalMemory = requiresPsee || logoRequiresPsee
                ? () => CpuDriverRuntime.InitializedBackend is { IsInitialized: true } active ? active
                    : CpuDriverRuntime.Backend is { IsInitialized: true } initialized ? initialized : null
                : null;
            if (hasSchema && capabilities!.Keyboard)
                devices.Add(new(path, capabilities, 0, capabilities.KeyboardZoneCount, schema, physicalMemory, requiresPsee));

            bool withholdLightbarWrites = AcerEcLightingProtocol.UsesLegacyLightbarState(
                PreySense.Core.Hardware.AcerModel.ProductName);
            var detectedLightbars = new List<string>();
            if (hasSchema && capabilities!.Lightbars && !schema.LedMaskAsUInt64 && !schema.ZoneColorAsUInt32 &&
                AcerEcLightingProtocol.GetLedCommandLength(capabilities.Major, capabilities.Minor) >= 12 &&
                Matches(metadata, "GetGamingLED", CimType.UInt32, false, CimType.UInt8, true, true))
            {
                using var input = instance.GetMethodParameters("GetGamingLED");
                input["gmInput"] = AcerEcLightingProtocol.LightbarCapabilityQuery;
                using var output = instance.InvokeMethod("GetGamingLED", input, null);
                if (output is not null && output["gmReturn"] is byte status && status == 0 && output["gmOutput"] is byte[] bytes)
                {
                    foreach (int side in new[] { 1, 2, 4, 8 })
                    {
                        int count = AcerEcLightingProtocol.DecodeLightbarLedCount(capabilities.Major, capabilities.Minor, side, status, bytes);
                        if (count <= 0) continue;

                        string target = side switch { 1 => "Front", 2 => "Left", 4 => "Right", 8 => "Rear", _ => "Unknown" };
                        if (withholdLightbarWrites)
                            detectedLightbars.Add($"{target} ({count} LEDs)");
                        else
                            devices.Add(new(path, capabilities, side, count, schema, null, requiresPseeEnable: false));
                    }
                }
            }

            if (canProbeEcLogo && IsEcLogoPresent(instance, signatures, out bool canReadColor))
            {
                bool isBaseLogo = hasCoverLogo || AcerEcLightingProtocol.IsBaseLogoModel(AcerModel.ProductName);
                var logoCaps = capabilities ?? new AcerEcLightingCapabilities(0, 0, false, false, 0);
                devices.Add(new(path, logoCaps, isBaseLogo ? BaseLogoSideSelector : CoverLogoSideSelector, 1,
                    schema, physicalMemory, logoRequiresPsee, canReadLogo: logoRequiresPsee && canReadColor));
            }

            diagnostic = devices.Count == 0
                ? "No supported EC lighting targets confirmed."
                : capabilities is not null
                    ? $"Confirmed {devices.Count} EC lighting target(s), Acer SMBIOS {capabilities.Major}.{capabilities.Minor}."
                    : $"Confirmed {devices.Count} EC lighting target(s).";
            if (withholdLightbarWrites && capabilities is { Lightbars: true })
            {
                string detected = detectedLightbars.Count > 0
                    ? $" The current per-side decoder reported {string.Join(", ", detectedLightbars)} from GetGamingLED."
                    : string.Empty;
                diagnostic += $" {PreySense.Core.Hardware.AcerModel.ProductName} uses a legacy SetGamingLED lightbar state. Lightbar writes are unqualified.{detected}";
            }
        }
        catch (Exception ex)
        {
            // Previously confirmed keyboard can remain usable when an optional bar query fails.
            diagnostic = "EC lighting discovery: " + ex.Message;
        }
        return devices;
    }

    internal static bool SupportsEcLogoWmi(IReadOnlyDictionary<string, EcWmiMethodSignature> signatures)
    {
        return signatures.TryGetValue("GetGamingLEDBehavior", out var getBehavior)
            && getBehavior.InputType == CimType.UInt32 && !getBehavior.InputIsArray
            && getBehavior.OutputType == CimType.UInt64 && !getBehavior.OutputIsArray
            && signatures.TryGetValue("SetGamingLEDBehavior", out var setBehavior)
            && setBehavior.InputType == CimType.UInt64 && !setBehavior.InputIsArray
            && setBehavior.OutputType == CimType.UInt32 && !setBehavior.OutputIsArray
            && signatures.TryGetValue("SetGamingLEDColor", out var setColor)
            && setColor.InputType == CimType.UInt64 && !setColor.InputIsArray
            && setColor.OutputType == CimType.UInt32 && !setColor.OutputIsArray;
    }

    private static bool IsEcLogoPresent(ManagementObject instance, IReadOnlyDictionary<string, EcWmiMethodSignature> signatures,
        out bool canReadColor)
    {
        canReadColor = signatures.TryGetValue("GetGamingLEDColor", out var getColor)
            && getColor.InputType == CimType.UInt32 && !getColor.InputIsArray
            && getColor.OutputType == CimType.UInt64 && !getColor.OutputIsArray;
        return ReadLogo(instance, "GetGamingLEDBehavior") is not null &&
            (!canReadColor || ReadLogo(instance, "GetGamingLEDColor") is not null);
    }

    private static ulong? ReadLogo(ManagementObject instance, string method)
    {
        try
        {
            using var input = instance.GetMethodParameters(method);
            input["gmInput"] = 1u;
            using var output = instance.InvokeMethod(method, input, null);
            if (output?["gmOutput"] is not object raw) return null;
            ulong value = Convert.ToUInt64(raw);
            return (value & 0xFF) == 0 ? value >> 8 : null;
        }
        catch (Exception ex) when (ex is ManagementException or System.Runtime.InteropServices.COMException
            or InvalidCastException or FormatException or OverflowException) { return null; }
    }

    internal static bool TryResolveWmiSchema(
        IReadOnlyDictionary<string, EcWmiMethodSignature> signatures,
        AcerEcLightingCapabilities capabilities,
        out EcWmiSchema schema)
    {
        schema = new EcWmiSchema();
        if (!signatures.TryGetValue("SetGamingKBBacklight", out var kbBacklight) ||
            kbBacklight.InputType != CimType.UInt8 || !kbBacklight.InputIsArray ||
            kbBacklight.OutputType != CimType.UInt32 || kbBacklight.OutputIsArray)
            return false;

        if (!signatures.TryGetValue("SetGamingRgbKb", out var rgbKb) || rgbKb.OutputIsArray)
            return false;

        bool zoneColorAsUInt32;
        if (rgbKb.InputType == CimType.UInt64 && !rgbKb.InputIsArray && rgbKb.OutputType == CimType.UInt32)
            zoneColorAsUInt32 = false;
        else if (rgbKb.InputType == CimType.UInt32 && !rgbKb.InputIsArray &&
                 rgbKb.OutputType is CimType.UInt64 or CimType.UInt32)
            zoneColorAsUInt32 = true;
        else
            return false;

        if (!signatures.TryGetValue("SetGamingLED", out var led) ||
            led.OutputType != CimType.UInt32 || led.OutputIsArray)
            return false;

        bool ledMaskAsUInt64;
        if (led.InputType == CimType.UInt8 && led.InputIsArray)
            ledMaskAsUInt64 = false;
        else if (led.InputType == CimType.UInt64 && !led.InputIsArray)
            ledMaskAsUInt64 = true;
        else
            return false;

        if ((zoneColorAsUInt32 || ledMaskAsUInt64) && !capabilities.Keyboard)
            return false;

        bool getBacklightTakesInput = !signatures.TryGetValue("GetGamingKBBacklight", out var getBacklight) ||
            getBacklight.HasInput;
        bool supportsSysInfo = signatures.TryGetValue("GetGamingSysInfo", out var sysInfo) &&
            sysInfo.InputType == CimType.UInt32 && !sysInfo.InputIsArray &&
            sysInfo.OutputType == CimType.UInt64 && !sysInfo.OutputIsArray;

        schema = new EcWmiSchema(ledMaskAsUInt64, zoneColorAsUInt32, getBacklightTakesInput, supportsSysInfo);
        return true;
    }

    private static Dictionary<string, EcWmiMethodSignature> ReadWmiSignatures(ManagementClass metadata)
    {
        var result = new Dictionary<string, EcWmiMethodSignature>(StringComparer.OrdinalIgnoreCase);
        foreach (MethodData method in metadata.Methods)
        {
            PropertyData? input = method.InParameters?.Properties.Cast<PropertyData>()
                .FirstOrDefault(p => p.Name.Equals("gmInput", StringComparison.OrdinalIgnoreCase));
            PropertyData? output = method.OutParameters?.Properties.Cast<PropertyData>()
                .FirstOrDefault(p => p.Name.Equals("gmOutput", StringComparison.OrdinalIgnoreCase));
            bool hasReturn = method.OutParameters?.Properties.Cast<PropertyData>()
                .Any(p => p.Name.Equals("gmReturn", StringComparison.OrdinalIgnoreCase) && p.Type == CimType.UInt8 && !p.IsArray) == true;
            result[method.Name] = new EcWmiMethodSignature(
                input?.Type, input?.IsArray == true,
                output?.Type, output?.IsArray == true,
                hasReturn);
        }
        return result;
    }

    private static bool Matches(ManagementClass metadata, string name, CimType inputType, bool inputArray, CimType outputType, bool outputArray, bool hasStatus = false)
    {
        var method = metadata.Methods.Cast<MethodData>().FirstOrDefault(m => m.Name.Equals(name, StringComparison.OrdinalIgnoreCase));
        if (method?.InParameters is null || method.OutParameters is null) return false;
        bool Property(ManagementBaseObject parameters, string property, CimType type, bool array) =>
            parameters.Properties.Cast<PropertyData>().Any(p => p.Name.Equals(property, StringComparison.OrdinalIgnoreCase) && p.Type == type && p.IsArray == array);
        return Property(method.InParameters, "gmInput", inputType, inputArray) &&
               Property(method.OutParameters, "gmOutput", outputType, outputArray) &&
               (!hasStatus || Property(method.OutParameters, "gmReturn", CimType.UInt8, false));
    }

    /// <param name="colors">Exactly LedCount packed colors, 0x00BBGGRR.</param>
    public void ApplyColors(ReadOnlySpan<uint> colors, byte brightness) =>
        ApplyColorsCore(colors, brightness, commitMultipleRounds: true);

    /// <summary>Single-round frame update for continuous software animations without multi-round commit sleeps.</summary>
    internal void ApplyFrameColors(ReadOnlySpan<uint> colors, byte brightness) =>
        ApplyColorsCore(colors, brightness, commitMultipleRounds: false);

    private void ApplyColorsCore(ReadOnlySpan<uint> colors, byte brightness, bool commitMultipleRounds)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        if (colors.Length != LedCount) throw new ArgumentException("Supply exactly one color per confirmed zone or LED.", nameof(colors));
        var colorValues = colors.ToArray();
        lock (TransportLock)
        {
            if (IsKeyboard)
            {
                // A reactive effect may send only black frames throughout resume recovery.
                // Check the controller again when typing first lights a zone.
                bool firstVisible = _awaitingVisibleFrame && brightness > 0 && colorValues.AsSpan().ContainsAnyExcept(0u);
                if (firstVisible) _pseeVerifiedApplied = false;
                EnsureKeyboardReadyUnsafe(allowImmediatePseeRetry: commitMultipleRounds || firstVisible);
                var mask = AcerEcLightingProtocol.EncodeKeyboardLedMaskPayload(
                    _capabilities.Major, _capabilities.Minor, colorValues, _schema.LedMaskAsUInt64);
                void WriteZones()
                {
                    _invoke("SetGamingLED", mask);
                    _invoke("SetGamingKBBacklight", AcerEcLightingProtocol.CreateKeyboardBrightness(brightness));
                    for (int i = 0; i < colorValues.Length; i++)
                    {
                        uint color = colorValues[i];
                        byte red = (byte)color, green = (byte)(color >> 8), blue = (byte)(color >> 16);
                        _invoke("SetGamingRgbKb", AcerEcLightingProtocol.EncodeKeyboardZoneColorPayload(
                            i, red, green, blue, _schema.ZoneColorAsUInt32));
                    }
                }
                WriteZones();
                _awaitingKeyboardWrite = false;
                if (_requiresPseeEnable && (commitMultipleRounds || firstVisible))
                {
                    bool reenabled = VerifyPseeAfterWmiWriteUnsafe();
                    if (firstVisible && reenabled)
                    {
                        // The EC can ignore colors received while disabled. The engine
                        // deduplicates unchanged frames, so replay this one once.
                        WriteZones();
                        _awaitingKeyboardWrite = VerifyPseeAfterWmiWriteUnsafe();
                    }
                }
                if (firstVisible) _awaitingVisibleFrame = false;
                return;
            }

            if (IsLogo)
            {
                uint color = colorValues[0];
                byte red = (byte)color, green = (byte)(color >> 8), blue = (byte)(color >> 16);
                ApplyLogoUnsafe(red, green, blue, brightness, 0, 1, commitMultipleRounds);
                return;
            }

            var barMask = AcerEcLightingProtocol.CreateLightbarLedMask(_capabilities.Major, _capabilities.Minor, SideSelector, colorValues);
            var barBrightness = AcerEcLightingProtocol.CreateLightbarBrightness(brightness);
            void WriteBarRound()
            {
                _invoke("SetGamingLED", barMask);
                _invoke("SetGamingKBBacklight", barBrightness);
                for (int i = 0; i < colorValues.Length; i++)
                {
                    uint color = colorValues[i];
                    byte red = (byte)color, green = (byte)(color >> 8), blue = (byte)(color >> 16);
                    _invoke("SetGamingRgbKb", AcerEcLightingProtocol.CreateLightbarColor(SideSelector, i, red, green, blue));
                }
            }

            if (commitMultipleRounds)
                CommitLightbar(WriteBarRound);
            else
                WriteBarRound();
        }
    }

    public void ApplyMode(byte mode, byte speed, byte brightness, byte direction, byte red, byte green, byte blue)
    {
        ObjectDisposedException.ThrowIf(_disposed, this);
        lock (TransportLock)
        {
            if (IsKeyboard)
            {
                EnsureKeyboardReadyUnsafe(allowImmediatePseeRetry: true);
                if (_schema.LedMaskAsUInt64 && LedCount > 0)
                {
                    _invoke("SetGamingLED", AcerEcLightingProtocol.CreateAllZonesEnabledLedMaskPayload(
                        _capabilities.Major, _capabilities.Minor, LedCount, asUInt64: true));
                }
                _invoke("SetGamingKBBacklight", AcerEcLightingProtocol.CreateKeyboardMode(mode, speed, brightness, direction, red, green, blue));
                if (_requiresPseeEnable)
                    VerifyPseeAfterWmiWriteUnsafe();
                _awaitingKeyboardWrite = false;
                return;
            }

            if (IsLogo)
            {
                byte behavior = mode switch
                {
                    1 => 1,
                    3 => 3,
                    4 => 4,
                    _ => throw new ArgumentOutOfRangeException(nameof(mode), "Unsupported EC logo effect mode.")
                };
                byte wireSpeed = behavior == 1 ? (byte)0 : Math.Clamp(speed, (byte)1, (byte)9);
                (byte lr, byte lg, byte lb) = behavior == 4 ? ((byte)0, (byte)0, (byte)0) : (red, green, blue);
                ApplyLogoUnsafe(lr, lg, lb, brightness, wireSpeed, behavior, explicitApply: true);
                return;
            }

            Span<uint> allEnabled = stackalloc uint[LedCount];
            allEnabled.Fill(1u);
            var barMask = AcerEcLightingProtocol.CreateLightbarLedMask(_capabilities.Major, _capabilities.Minor, SideSelector, allEnabled);
            var barMode = AcerEcLightingProtocol.CreateLightbarMode(mode, speed, brightness, direction, red, green, blue);
            CommitLightbar(() =>
            {
                _invoke("SetGamingLED", barMask);
                _invoke("SetGamingKBBacklight", barMode);
            });
        }
    }

    private void ApplyLogoUnsafe(byte red, byte green, byte blue, byte brightness, byte speed, byte behavior, bool explicitApply)
    {
        bool wasOwned = _pseeOwnedByUs;
        try
        {
            bool verify = _requiresPseeEnable && brightness > 0 && (explicitApply || !_pseeVerifiedApplied);
            if (verify)
            {
                if (explicitApply || Environment.TickCount64 >= _nextPseeRetryTick)
                {
                    _pseeVerifiedApplied = false;
                    EnsurePseeEnabledUnsafe();
                }
                if (!_pseeVerifiedApplied)
                    throw new InvalidOperationException("Acer EC logo enablement could not be verified.");
            }
            ulong color = AcerEcLightingProtocol.CreateLogoLedColorPayload(red, green, blue, brightness, speed);
            for (int attempt = 0; attempt < 2; attempt++)
            {
                _invoke("SetGamingLEDColor", color);
                if (verify || explicitApply || _lastLogoBehavior != behavior)
                {
                    _invoke("SetGamingLEDBehavior", AcerEcLightingProtocol.CreateLogoLedBehaviorPayload(behavior));
                    _lastLogoBehavior = behavior;
                }
                if (!verify) return;
                if (VerifyPseeAfterWmiWriteUnsafe()) continue;
                if (!_pseeVerifiedApplied)
                    throw new InvalidOperationException("Acer EC logo enablement could not be verified after the lighting update.");

                // WMBH 0x0B and 0x0D echo the requested behavior and RGB/brightness/speed.
                // Check explicit changes only, never the continuous frame stream.
                if (!explicitApply || _readLogo is null) return;
                if (_readLogo("GetGamingLEDBehavior") is not ulong actualBehavior ||
                    _readLogo("GetGamingLEDColor") is not ulong actualColor)
                    throw new InvalidOperationException("Acer EC logo settings could not be read back.");
                if (actualBehavior == behavior && actualColor == color >> 8) return;
            }
            throw new InvalidOperationException("Acer EC logo enablement or settings did not match after retry.");
        }
        catch
        {
            _lastLogoBehavior = null;
            _pseeVerifiedApplied = false;
            if (!wasOwned) RestorePseeUnsafe();
            throw;
        }
    }

    public bool TryReadBrightness(out int brightness)
    {
        brightness = 0;
        if (_disposed || _getBacklight is null) return false;
        lock (TransportLock)
        {
            if (_disposed) return false;
            uint[] slots = !_schema.GetBacklightTakesInput ? [0u] : IsKeyboard ? [1u] : [1u, 2u, 3u];
            foreach (uint slot in slots)
            {
                try
                {
                    var (success, output) = _getBacklight(slot);
                    if (success && output.Length >= 3)
                    {
                        brightness = Math.Clamp((int)output[2], 0, 100);
                        return true;
                    }
                }
                catch { }
            }
            return false;
        }
    }

    internal void ResetPlatformEnablementVerification()
    {
        lock (TransportLock)
        {
            if (_disposed) return;
            _keyboardInitialized = false;
            _awaitingKeyboardWrite = _awaitingVisibleFrame = IsKeyboard && _requiresPseeEnable;
            _pseeVerifiedApplied = false;
            _nextPseeRetryTick = 0;
            _lastLogoBehavior = null;
        }
    }

    public PseeVerificationResult VerifyPseeReadback()
    {
        lock (TransportLock)
        {
            if (_disposed || !IsKeyboard || !_requiresPseeEnable)
                return new(Supported: false, Verified: false, RegisterValue: null, Summary: "not applicable");
            if (_awaitingKeyboardWrite)
                return new(Supported: true, Verified: false, RegisterValue: null, Summary: "waiting for keyboard lighting write");
            var memory = _physicalMemoryProvider?.Invoke();
            if (memory is null)
            {
                _pseeVerifiedApplied = false;
                return new(Supported: true, Verified: false, RegisterValue: null, Summary: "physical memory access unavailable");
            }
            if (!memory.ReadPhysicalByte(AcerEcLightingProtocol.ClubmanPseePhysicalAddress, out byte current))
            {
                _pseeVerifiedApplied = false;
                return new(Supported: true, Verified: false, RegisterValue: null, Summary: "register read failed");
            }
            _initialPseeWasSet ??= (current & AcerEcLightingProtocol.ClubmanPseeBitMask) != 0;
            if ((current & AcerEcLightingProtocol.ClubmanPseeBitMask) != 0)
            {
                _pseeVerifiedApplied = true;
                _loggedPseeUnavailable = false;
                return new(Supported: true, Verified: true, RegisterValue: current, Summary: $"verified (0x{current:X2})");
            }
            _pseeVerifiedApplied = false;
            return new(Supported: true, Verified: false, RegisterValue: current, Summary: $"bit 4 clear (0x{current:X2})");
        }
    }

    private const long FramePseeRetryCooldownMs = 2000;

    private void EnsureKeyboardReadyUnsafe(bool allowImmediatePseeRetry)
    {
        if (!IsKeyboard || _disposed) return;
        if (_schema.LedMaskAsUInt64 && !_keyboardInitialized)
        {
            _keyboardInitialized = true;
            try { _invokeSysInfo?.Invoke(0u); }
            catch (Exception ex) { AppLogger.Log($"Acer EC GetGamingSysInfo warmup skipped: {ex.Message}"); }
        }

        if (_requiresPseeEnable && !_pseeVerifiedApplied)
        {
            long now = Environment.TickCount64;
            if (allowImmediatePseeRetry || now >= _nextPseeRetryTick)
                EnsurePseeEnabledUnsafe();
        }
    }

    private void EnsurePseeEnabledUnsafe()
    {
        var memory = _physicalMemoryProvider?.Invoke();
        if (memory is null)
        {
            _nextPseeRetryTick = Environment.TickCount64 + FramePseeRetryCooldownMs;
            if (!_loggedPseeUnavailable)
            {
                _loggedPseeUnavailable = true;
                AppLogger.Warn("Acer EC lighting: PSEE register (0xFE0B0803 bit 4) could not be verified because physical memory access is unavailable.");
            }
            return;
        }

        if (!memory.ReadPhysicalByte(AcerEcLightingProtocol.ClubmanPseePhysicalAddress, out byte current))
        {
            _nextPseeRetryTick = Environment.TickCount64 + FramePseeRetryCooldownMs;
            if (!_loggedPseeUnavailable)
            {
                _loggedPseeUnavailable = true;
                AppLogger.Warn("Acer EC lighting: failed to read PSEE register (0xFE0B0803).");
            }
            return;
        }

        _initialPseeWasSet ??= (current & AcerEcLightingProtocol.ClubmanPseeBitMask) != 0;
        if ((current & AcerEcLightingProtocol.ClubmanPseeBitMask) != 0)
        {
            _pseeVerifiedApplied = true;
            _nextPseeRetryTick = 0;
            _loggedPseeUnavailable = false;
            return;
        }

        byte target = (byte)(current | AcerEcLightingProtocol.ClubmanPseeBitMask);
        bool written = memory.WritePhysicalByte(AcerEcLightingProtocol.ClubmanPseePhysicalAddress, target);
        // Retain ownership for rollback even if the first read following a successful write fails.
        if (written && _initialPseeWasSet == false) _pseeOwnedByUs = true;
        if (!written || !memory.ReadPhysicalByte(AcerEcLightingProtocol.ClubmanPseePhysicalAddress, out byte verify) ||
            (verify & AcerEcLightingProtocol.ClubmanPseeBitMask) == 0)
        {
            _nextPseeRetryTick = Environment.TickCount64 + FramePseeRetryCooldownMs;
            if (!_loggedPseeUnavailable)
            {
                _loggedPseeUnavailable = true;
                AppLogger.Warn("Acer EC lighting: PSEE register (0xFE0B0803 bit 4) write/readback failed.");
            }
            return;
        }

        _pseeVerifiedApplied = true;
        _nextPseeRetryTick = 0;
        _loggedPseeUnavailable = false;
        AppLogger.Info($"Acer EC lighting: enabled PSEE flag (0xFE0B0803 bit 4, readback=0x{verify:X2}) for {Name}.");
    }

    // True only when the flag dropped during the write and was successfully restored.
    private bool VerifyPseeAfterWmiWriteUnsafe()
    {
        var memory = _physicalMemoryProvider?.Invoke();
        if (memory is null)
        {
            _pseeVerifiedApplied = false;
            return false;
        }

        if (!memory.ReadPhysicalByte(AcerEcLightingProtocol.ClubmanPseePhysicalAddress, out byte current))
        {
            _pseeVerifiedApplied = false;
            if (!_loggedPseeUnavailable)
            {
                _loggedPseeUnavailable = true;
                AppLogger.Warn("Acer EC lighting: post-WMI PSEE register readback failed (0xFE0B0803).");
            }
            return false;
        }

        if ((current & AcerEcLightingProtocol.ClubmanPseeBitMask) != 0)
        {
            _initialPseeWasSet ??= true;
            _pseeVerifiedApplied = true;
            _loggedPseeUnavailable = false;
            return false;
        }

        _pseeVerifiedApplied = false;
        _initialPseeWasSet ??= false;
        if (!_loggedPseeUnavailable)
            AppLogger.Warn($"Acer EC lighting: PSEE flag (0xFE0B0803 bit 4) was clear after WMI write (0x{current:X2}); re-enabling.");
        EnsurePseeEnabledUnsafe();
        return _pseeVerifiedApplied;
    }

    private void RestorePseeUnsafe()
    {
        if (!_pseeOwnedByUs || _initialPseeWasSet != false)
            return;
        var memory = _physicalMemoryProvider?.Invoke();
        if (memory is null)
            return;
        if (!memory.ReadPhysicalByte(AcerEcLightingProtocol.ClubmanPseePhysicalAddress, out byte current))
            return;
        if ((current & AcerEcLightingProtocol.ClubmanPseeBitMask) != 0)
        {
            byte restored = (byte)(current & ~AcerEcLightingProtocol.ClubmanPseeBitMask);
            if (!memory.WritePhysicalByte(AcerEcLightingProtocol.ClubmanPseePhysicalAddress, restored) ||
                !memory.ReadPhysicalByte(AcerEcLightingProtocol.ClubmanPseePhysicalAddress, out byte verify) ||
                (verify & AcerEcLightingProtocol.ClubmanPseeBitMask) != 0)
            {
                AppLogger.Log("Acer EC lighting: PSEE register restoration readback did not confirm cleared bit 4.");
                return;
            }
        }
        _pseeOwnedByUs = false;
    }

    private static void TryInvokeSysInfo(ManagementObject instance, uint query)
    {
        try
        {
            using var input = instance.GetMethodParameters("GetGamingSysInfo");
            input["gmInput"] = query;
            using var _ = instance.InvokeMethod("GetGamingSysInfo", input, null);
        }
        catch { }
    }

    private static (bool Success, byte[] Output) TryInvokeGetBacklight(ManagementObject instance, uint slot, bool takesInput)
    {
        try
        {
            ManagementBaseObject? input = null;
            try
            {
                if (takesInput)
                {
                    input = instance.GetMethodParameters("GetGamingKBBacklight");
                    if (input?.Properties.Cast<PropertyData>().Any(p => p.Name.Equals("gmInput", StringComparison.OrdinalIgnoreCase)) == true)
                    {
                        input["gmInput"] = slot;
                    }
                    else
                    {
                        input?.Dispose();
                        input = null;
                    }
                }
                using var output = instance.InvokeMethod("GetGamingKBBacklight", input, null);
                if (output is not null && output["gmReturn"] is byte status && status == 0 && output["gmOutput"] is byte[] bytes)
                    return (true, bytes);
            }
            finally
            {
                input?.Dispose();
            }
        }
        catch { }
        return (false, Array.Empty<byte>());
    }

    private void CommitLightbar(Action round)
    {
        // PH16-71 lightbar firmware only commits color/mode changes reliably when repeated 3 times, 65 ms apart.
        for (int i = 0; i < LightbarCommitRounds; i++)
        {
            if (i > 0) _sleep(LightbarCommitGapMs);
            round();
        }
    }

    private static void InvokeWmi(ManagementObject instance, string method, object value)
    {
        using var input = instance.GetMethodParameters(method);
        input["gmInput"] = value;
        using var output = instance.InvokeMethod(method, input, null);
        if (output is null)
            throw new InvalidOperationException($"Acer EC {method} returned no output for gmInput={FormatWmiInput(value)}.");

        object? rawOutput = output["gmOutput"];
        if (rawOutput is null)
            throw new InvalidOperationException($"Acer EC {method} returned no gmOutput for gmInput={FormatWmiInput(value)}.");

        ulong result;
        try
        {
            result = Convert.ToUInt64(rawOutput);
        }
        catch (Exception ex)
        {
            throw new InvalidOperationException(
                $"Acer EC {method} returned an unreadable gmOutput ({rawOutput.GetType().Name}) for gmInput={FormatWmiInput(value)}.", ex);
        }

        if ((result & 0xFF) != 0)
            throw new InvalidOperationException(
                $"Acer EC {method} rejected the lighting update (gmOutput=0x{result:X8}, gmInput={FormatWmiInput(value)}).");
    }

    private static string FormatWmiInput(object value) => value switch
    {
        byte[] bytes => Convert.ToHexString(bytes),
        ulong number => $"0x{number:X16}",
        uint number => $"0x{number:X8}",
        _ => value.ToString() ?? "<null>"
    };

    public void Dispose()
    {
        lock (TransportLock)
        {
            if (_disposed) return;
            RestorePseeUnsafe();
            _disposed = true;
            _disposeAction?.Invoke();
        }
    }
}
