// Copyright (C) 2026 Hammad Ahmed and PreySense contributors
// SPDX-License-Identifier: GPL-3.0-or-later

using System;
using System.Collections.Generic;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using System.Windows.Interop;
using PreySense.Helpers;
using PreySense.Rgb;

namespace PreySense.Frontend.Services;

/// <summary>
/// Listens to Windows Raw Input (<c>WM_INPUT</c> + <c>RIDEV_INPUTSINK</c>) so laptop
/// lighting idle wake and timeout reset respond only to the built-in keyboard, ignoring
/// external USB/Bluetooth keyboards while falling back cleanly when unavailable.
/// </summary>
[SupportedOSPlatform("windows")]
internal sealed class BuiltInKeyboardWatcher : IDisposable
{
    internal readonly record struct KeyboardPnpMetadata(
        string? ParentInstanceId,
        bool? InLocalMachineContainer,
        uint? RemovalPolicy);

    private const int WM_INPUT = 0x00FF;
    private const int WM_INPUT_DEVICE_CHANGE = 0x00FE;
    private const uint RIM_TYPEKEYBOARD = 1;
    private const uint RID_INPUT = 0x10000003;
    private const uint RIDI_DEVICENAME = 0x20000007;
    private const uint RIDEV_INPUTSINK = 0x00000100;
    private const uint RIDEV_DEVNOTIFY = 0x00002000;
    private const ushort RI_KEY_BREAK = 0x0001;
    private const ushort RI_KEY_E0 = 0x0002;
    private const uint RemovalPolicyExpectSurpriseRemoval = 3;
    private const int CrSuccess = 0;
    private const uint DevPropTypeBoolean = 17;
    private const uint DevPropTypeUint32 = 7;
    private const uint DevPropTypeString = 18;
    private const uint CmLocateDevNodeNormal = 0x00000000;
    private static readonly IntPtr HwndMessage = new(-3);

    private readonly Dictionary<IntPtr, bool> _deviceBuiltInCache = new();
    private readonly System.Windows.Threading.Dispatcher? _dispatcher;
    private HwndSource? _hwndSource;
    private bool _registeredRawInput;
    private bool _disposed;

    internal event Action<nint, uint, uint, bool, bool, long>? BuiltInTransition;
    internal event Action? DevicesReset;

    public BuiltInKeyboardWatcher()
        : this(startWatcher: true)
    {
    }

    internal BuiltInKeyboardWatcher(bool startWatcher)
    {
        if (!startWatcher)
            return;

        _dispatcher = System.Windows.Application.Current?.Dispatcher;
        if (_dispatcher is null)
            return;

        if (_dispatcher.CheckAccess())
            InitializeOnUiThread();
        else
            _ = _dispatcher.BeginInvoke(InitializeOnUiThread);
    }

    internal void RecoverAfterWake()
    {
        if (_disposed) return;
        KeyboardActivity.ResetHeldScanKeys();
        _deviceBuiltInCache.Clear();
        DevicesReset?.Invoke();
        InitializeOnUiThread();
    }

    private void InitializeOnUiThread()
    {
        if (_disposed)
            return;

        try
        {
            // Renew the registration on the existing HWND even if standby never
            // delivered a keyboard removal/arrival pair.
            if (_hwndSource is null || _hwndSource.IsDisposed)
            {
                _hwndSource = new HwndSource(new HwndSourceParameters("PreySenseRawInputSink")
                {
                    ParentWindow = HwndMessage,
                    Width = 0,
                    Height = 0,
                    WindowStyle = 0
                });
                _hwndSource.AddHook(WndProc);
            }

            var devices = new[]
            {
                new RAWINPUTDEVICE
                {
                    usUsagePage = 0x01, // Generic Desktop Controls
                    usUsage = 0x06,     // Keyboard
                    dwFlags = RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
                    hwndTarget = _hwndSource.Handle
                }
            };

            if (!RegisterRawInputDevices(devices, (uint)devices.Length, (uint)Marshal.SizeOf<RAWINPUTDEVICE>()))
            {
                AppLogger.Log($"BuiltInKeyboardWatcher: RegisterRawInputDevices failed (error {Marshal.GetLastWin32Error()}); falling back to global keyboard wake.");
                KeyboardActivity.SetBuiltInWakeIsolationActive(false);
                DisposeHwndOnUiThread();
                return;
            }

            _registeredRawInput = true;
            RefreshIsolationState();
        }
        catch (Exception ex)
        {
            AppLogger.Log($"BuiltInKeyboardWatcher init failed: {ex.Message}; falling back to global keyboard wake.");
            KeyboardActivity.SetBuiltInWakeIsolationActive(false);
            DisposeHwndOnUiThread();
        }
    }

    private void HandleDeviceOrPowerChange()
    {
        if (_disposed || !_registeredRawInput || _hwndSource is null || _hwndSource.IsDisposed)
            return;

        _deviceBuiltInCache.Clear();
        DevicesReset?.Invoke();
        RefreshIsolationState();
    }

    private void RefreshIsolationState()
    {
        if (_disposed || !_registeredRawInput)
        {
            KeyboardActivity.SetBuiltInWakeIsolationActive(false);
            return;
        }

        bool foundBuiltIn = HasBuiltInKeyboard();
        bool previous = KeyboardActivity.IsBuiltInWakeIsolationActive;
        KeyboardActivity.SetBuiltInWakeIsolationActive(foundBuiltIn);

        if (foundBuiltIn != previous)
        {
            AppLogger.Log(foundBuiltIn
                ? "BuiltInKeyboardWatcher: built-in keyboard detected; external USB/Bluetooth keyboards will not wake lighting."
                : "BuiltInKeyboardWatcher: no built-in keyboard detected; using global keyboard wake fallback.");
        }
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (_disposed)
            return IntPtr.Zero;

        if (msg == WM_INPUT)
            ProcessRawInput(lParam);
        else if (msg == WM_INPUT_DEVICE_CHANGE)
            HandleDeviceOrPowerChange();

        return IntPtr.Zero;
    }

    private void ProcessRawInput(IntPtr hRawInput)
    {
        uint expectedSize = (uint)Marshal.SizeOf<RAWINPUT_KEYBOARD>();
        uint size = expectedSize;
        uint headerSize = (uint)Marshal.SizeOf<RAWINPUTHEADER>();
        uint read = GetRawInputData(hRawInput, RID_INPUT, out RAWINPUT_KEYBOARD raw, ref size, headerSize);
        if (read == uint.MaxValue || read < expectedSize)
            return;
        if (raw.Header.dwType != RIM_TYPEKEYBOARD || raw.Header.hDevice == IntPtr.Zero)
            return;
        bool down = (raw.Keyboard.Flags & RI_KEY_BREAK) == 0;
        bool extended = (raw.Keyboard.Flags & RI_KEY_E0) != 0;
        bool builtIn = IsBuiltInKeyboardDevice(raw.Header.hDevice);
        KeyboardActivity.NoteKeyboardTransition(raw.Keyboard.MakeCode, extended, down, raw.Keyboard.VKey,
            fromRawInput: true, builtIn: builtIn);
        if (builtIn)
            BuiltInTransition?.Invoke(raw.Header.hDevice, raw.Keyboard.VKey, raw.Keyboard.MakeCode, extended, down,
                Environment.TickCount64);
    }

    private bool IsBuiltInKeyboardDevice(IntPtr hDevice)
    {
        if (_deviceBuiltInCache.TryGetValue(hDevice, out bool cached))
            return cached;

        bool isBuiltIn = ClassifyKeyboardDevice(GetDeviceName(hDevice), TryQueryPnpMetadata);
        if (_deviceBuiltInCache.Count > 64)
            _deviceBuiltInCache.Clear();
        _deviceBuiltInCache[hDevice] = isBuiltIn;
        return isBuiltIn;
    }

    private static bool HasBuiltInKeyboard()
    {
        uint count = 0;
        uint structSize = (uint)Marshal.SizeOf<RAWINPUTDEVICELIST>();
        if (GetRawInputDeviceList(null, ref count, structSize) != 0 || count == 0)
            return false;

        var list = new RAWINPUTDEVICELIST[count];
        uint filled = GetRawInputDeviceList(list, ref count, structSize);
        if (filled == uint.MaxValue)
            return false;

        for (int i = 0; i < filled; i++)
        {
            if (list[i].dwType != RIM_TYPEKEYBOARD)
                continue;
            if (ClassifyKeyboardDevice(GetDeviceName(list[i].hDevice), TryQueryPnpMetadata))
                return true;
        }
        return false;
    }

    internal static bool ClassifyKeyboardDevice(string? deviceName, Func<string, KeyboardPnpMetadata?>? pnpProbe = null)
    {
        if (string.IsNullOrWhiteSpace(deviceName))
            return false;

        // Explicitly reject virtual, remote desktop, Bluetooth, and non-keyboard button converters.
        if (deviceName.Contains("RDP_KBD", StringComparison.OrdinalIgnoreCase)
            || deviceName.Contains("TS_KBD", StringComparison.OrdinalIgnoreCase)
            || deviceName.Contains("TERMINPUT", StringComparison.OrdinalIgnoreCase)
            || deviceName.Contains("CONVERTEDDEVICE", StringComparison.OrdinalIgnoreCase)
            || deviceName.Contains("BTH#", StringComparison.OrdinalIgnoreCase)
            || deviceName.Contains("BTHENUM#", StringComparison.OrdinalIgnoreCase)
            || deviceName.Contains("BTHLE#", StringComparison.OrdinalIgnoreCase)
            || deviceName.Contains("{00001812-", StringComparison.OrdinalIgnoreCase))
        {
            return false;
        }

        // Traditional PS/2 and ACPI keyboards.
        if (deviceName.Contains("ACPI#", StringComparison.OrdinalIgnoreCase))
            return true;

        // Acer EC HID keyboard collection (used on modern Predator/Nitro EC-HID laptops).
        if (deviceName.Contains("HID#1025174B", StringComparison.OrdinalIgnoreCase))
            return true;

        // Known internal OEM USB per-key laptop keyboards (Acer/Chicony, Darfon, Sunrex).
        if (TryParseVidPid(deviceName, out ushort vid, out ushort pid) && IsKnownInternalOemKeyboard(vid, pid))
            return true;

        // General non-ACPI detection via Windows PnP container / parent / removal policy metadata
        // (covers I2C HID, SPI HID, and internal motherboard USB keyboards marked InLocalMachineContainer).
        KeyboardPnpMetadata? pnp = pnpProbe?.Invoke(deviceName);
        if (pnp is null)
            return false;

        if (!string.IsNullOrEmpty(pnp.Value.ParentInstanceId))
        {
            string parent = pnp.Value.ParentInstanceId;
            if (parent.StartsWith("BTH", StringComparison.OrdinalIgnoreCase)
                || parent.StartsWith("ButtonConverter\\", StringComparison.OrdinalIgnoreCase))
            {
                return false;
            }
            if (parent.StartsWith("ACPI\\", StringComparison.OrdinalIgnoreCase)
                || parent.StartsWith("I2C\\", StringComparison.OrdinalIgnoreCase)
                || parent.StartsWith("SPI\\", StringComparison.OrdinalIgnoreCase))
            {
                return true;
            }
        }

        return pnp.Value.InLocalMachineContainer == true
            && pnp.Value.RemovalPolicy != RemovalPolicyExpectSurpriseRemoval;
    }

    internal static bool IsKnownInternalOemKeyboard(ushort vid, ushort pid) => vid switch
    {
        0x04F2 => pid is 0x0117 or 0x0119 or 0x011A || OemUsbLightingProtocol.IsKnownProduct(OemUsbKeyboardFamily.Acer, pid),
        0x0D62 => OemUsbLightingProtocol.IsKnownProduct(OemUsbKeyboardFamily.Darfon, pid),
        0x05AF => OemUsbLightingProtocol.IsKnownProduct(OemUsbKeyboardFamily.Sunrex, pid),
        _ => false
    };

    internal static bool TryParseVidPid(string deviceName, out ushort vid, out ushort pid)
    {
        vid = 0;
        pid = 0;
        int vidIdx = deviceName.IndexOf("VID_", StringComparison.OrdinalIgnoreCase);
        int pidIdx = deviceName.IndexOf("PID_", StringComparison.OrdinalIgnoreCase);
        if (vidIdx < 0 || pidIdx < 0 || vidIdx + 8 > deviceName.Length || pidIdx + 8 > deviceName.Length)
            return false;

        return ushort.TryParse(deviceName.AsSpan(vidIdx + 4, 4), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out vid)
            && ushort.TryParse(deviceName.AsSpan(pidIdx + 4, 4), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out pid);
    }

    private static KeyboardPnpMetadata? TryQueryPnpMetadata(string deviceInterfacePath)
    {
        try
        {
            string? instanceId = TryGetInterfaceInstanceId(deviceInterfacePath)
                ?? TryParseInstanceIdFromDeviceInterfacePath(deviceInterfacePath);
            if (string.IsNullOrEmpty(instanceId))
                return null;

            if (CM_Locate_DevNodeW(out uint devInst, instanceId, CmLocateDevNodeNormal) != CrSuccess || devInst == 0)
                return null;

            string? parent = TryGetDevNodeStringProperty(devInst, in DevpkeyDeviceParent);
            bool? inLocalContainer = TryGetDevNodeBoolProperty(devInst, in DevpkeyDeviceInLocalMachineContainer);
            uint? removalPolicy = TryGetDevNodeUInt32Property(devInst, in DevpkeyDeviceRemovalPolicy);
            return new KeyboardPnpMetadata(parent, inLocalContainer, removalPolicy);
        }
        catch
        {
            return null;
        }
    }

    internal static string? TryParseInstanceIdFromDeviceInterfacePath(string deviceInterfacePath)
    {
        if (string.IsNullOrWhiteSpace(deviceInterfacePath))
            return null;

        string trimmed = deviceInterfacePath.StartsWith(@"\\?\", StringComparison.Ordinal)
            ? deviceInterfacePath[4..]
            : deviceInterfacePath;
        int guidIdx = trimmed.LastIndexOf("#{", StringComparison.Ordinal);
        if (guidIdx > 0)
            trimmed = trimmed[..guidIdx];

        string candidate = trimmed.Replace('#', '\\');
        return candidate.Contains('\\', StringComparison.Ordinal) ? candidate : null;
    }

    private static string? TryGetInterfaceInstanceId(string deviceInterfacePath)
    {
        uint size = 0;
        var key = DevpkeyDeviceInstanceId;
        int cr = CM_Get_Device_Interface_PropertyW(deviceInterfacePath, ref key, out uint propType, null, ref size, 0);
        if (cr != 0x0000001A /* CR_BUFFER_SMALL */ && cr != CrSuccess)
            return null;
        if (size < 2 || size > 4096)
            return null;

        byte[] buffer = new byte[size];
        cr = CM_Get_Device_Interface_PropertyW(deviceInterfacePath, ref key, out propType, buffer, ref size, 0);
        if (cr != CrSuccess || propType != DevPropTypeString || size < 2)
            return null;

        return MemoryMarshal.Cast<byte, char>(buffer.AsSpan(0, (int)size)).TrimEnd('\0').ToString();
    }

    private static string? TryGetDevNodeStringProperty(uint devInst, in DevPropKey propertyKey)
    {
        uint size = 0;
        var key = propertyKey;
        int cr = CM_Get_DevNode_PropertyW(devInst, ref key, out uint propType, null, ref size, 0);
        if (cr != 0x0000001A && cr != CrSuccess)
            return null;
        if (size < 2 || size > 4096)
            return null;

        byte[] buffer = new byte[size];
        cr = CM_Get_DevNode_PropertyW(devInst, ref key, out propType, buffer, ref size, 0);
        if (cr != CrSuccess || propType != DevPropTypeString || size < 2)
            return null;

        return MemoryMarshal.Cast<byte, char>(buffer.AsSpan(0, (int)size)).TrimEnd('\0').ToString();
    }

    private static bool? TryGetDevNodeBoolProperty(uint devInst, in DevPropKey propertyKey)
    {
        uint size = 1;
        byte[] buffer = new byte[4];
        var key = propertyKey;
        int cr = CM_Get_DevNode_PropertyW(devInst, ref key, out uint propType, buffer, ref size, 0);
        if (cr != CrSuccess || propType != DevPropTypeBoolean || size < 1)
            return null;
        return buffer[0] != 0;
    }

    private static uint? TryGetDevNodeUInt32Property(uint devInst, in DevPropKey propertyKey)
    {
        uint size = 4;
        byte[] buffer = new byte[4];
        var key = propertyKey;
        int cr = CM_Get_DevNode_PropertyW(devInst, ref key, out uint propType, buffer, ref size, 0);
        if (cr != CrSuccess || propType != DevPropTypeUint32 || size < 4)
            return null;
        return BitConverter.ToUInt32(buffer, 0);
    }

    private static string GetDeviceName(IntPtr hDevice)
    {
        uint charCount = 0;
        if (GetRawInputDeviceInfo(hDevice, RIDI_DEVICENAME, null, ref charCount) != 0 || charCount == 0 || charCount > 4096)
            return string.Empty;

        var buffer = new char[charCount];
        uint result = GetRawInputDeviceInfo(hDevice, RIDI_DEVICENAME, buffer, ref charCount);
        if (result == uint.MaxValue || result == 0)
            return string.Empty;

        return new string(buffer, 0, (int)Math.Min(result, buffer.Length)).TrimEnd('\0');
    }

    private void DisposeHwndOnUiThread()
    {
        if (_hwndSource is null)
            return;
        try
        {
            _hwndSource.RemoveHook(WndProc);
            _hwndSource.Dispose();
        }
        catch { }
        _hwndSource = null;
        _registeredRawInput = false;
    }

    public void Dispose()
    {
        if (_disposed)
            return;
        _disposed = true;
        KeyboardActivity.SetBuiltInWakeIsolationActive(false);

        if (_dispatcher is not null && !_dispatcher.HasShutdownStarted)
        {
            if (_dispatcher.CheckAccess())
                DisposeHwndOnUiThread();
            else
                _ = _dispatcher.BeginInvoke(DisposeHwndOnUiThread);
        }
        else
        {
            DisposeHwndOnUiThread();
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RAWINPUTDEVICE
    {
        public ushort usUsagePage;
        public ushort usUsage;
        public uint dwFlags;
        public IntPtr hwndTarget;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RAWINPUTHEADER
    {
        public uint dwType;
        public uint dwSize;
        public IntPtr hDevice;
        public IntPtr wParam;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RAWKEYBOARD
    {
        public ushort MakeCode;
        public ushort Flags;
        public ushort Reserved;
        public ushort VKey;
        public uint Message;
        public uint ExtraInformation;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RAWINPUT_KEYBOARD
    {
        public RAWINPUTHEADER Header;
        public RAWKEYBOARD Keyboard;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct RAWINPUTDEVICELIST
    {
        public IntPtr hDevice;
        public uint dwType;
    }

    [StructLayout(LayoutKind.Sequential)]
    private readonly struct DevPropKey(Guid fmtid, uint pid)
    {
        public readonly Guid fmtid = fmtid;
        public readonly uint pid = pid;
    }

    private static readonly DevPropKey DevpkeyDeviceInstanceId = new(new Guid(0x78c34fc8, 0x104a, 0x4aca, 0x9e, 0xa4, 0x52, 0x4d, 0x52, 0x99, 0x6e, 0x57), 256);
    private static readonly DevPropKey DevpkeyDeviceParent = new(new Guid(0x4340a6c5, 0x93fa, 0x4706, 0x97, 0x2c, 0x7b, 0x64, 0x80, 0x08, 0xa5, 0xa7), 8);
    private static readonly DevPropKey DevpkeyDeviceRemovalPolicy = new(new Guid(0x4340a6c5, 0x93fa, 0x4706, 0x97, 0x2c, 0x7b, 0x64, 0x80, 0x08, 0xa5, 0xa7), 12);
    private static readonly DevPropKey DevpkeyDeviceInLocalMachineContainer = new(new Guid(0x8c7ed206, 0x3f8a, 0x4827, 0xb3, 0xab, 0xae, 0x9e, 0x1f, 0xae, 0xfc, 0x6c), 4);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool RegisterRawInputDevices([In] RAWINPUTDEVICE[] pRawInputDevices, uint uiNumDevices, uint cbSize);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint GetRawInputData(IntPtr hRawInput, uint uiCommand, out RAWINPUT_KEYBOARD pData, ref uint pcbSize, uint cbSizeHeader);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint GetRawInputDeviceList([Out] RAWINPUTDEVICELIST[]? pRawInputDeviceList, ref uint puiNumDevices, uint cbSize);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern uint GetRawInputDeviceInfo(IntPtr hDevice, uint uiCommand, [Out] char[]? pData, ref uint pcbSize);

    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    private static extern int CM_Get_Device_Interface_PropertyW(
        string pszDeviceInterface,
        ref DevPropKey propertyKey,
        out uint propertyType,
        [Out] byte[]? propertyBuffer,
        ref uint propertyBufferSize,
        uint ulFlags);

    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    private static extern int CM_Locate_DevNodeW(out uint pdnDevInst, string pDeviceId, uint ulFlags);

    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    private static extern int CM_Get_DevNode_PropertyW(
        uint dnDevInst,
        ref DevPropKey propertyKey,
        out uint propertyType,
        [Out] byte[]? propertyBuffer,
        ref uint propertyBufferSize,
        uint ulFlags);
}
