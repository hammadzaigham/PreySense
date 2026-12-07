<#
.SYNOPSIS
    Targeted read-only event diagnostic for Acer Predator/Mode hotkeys (UsagePage 0x0088 HID, WH_KEYBOARD_LL, and ACPI/WMI).

.DESCRIPTION
    Concurrently listens for a bounded duration (default 20 seconds) without modifying any hardware state:
      1. Raw HID input reports on non-exclusive UsagePage 0x0088 collections (e.g. VID_04F2&PID_0117 MI_02&Col03, 1025174B)
      2. Low-level keyboard hook (WH_KEYBOARD_LL) events for non-standard keys (scan 0x75/0x85, vk 0xFF/0x00/0x08)
         and number keys 1-5 / R / G (logged only with timestamp and VK/scan so combos can be correlated)
      3. WMI APGeEvent / AcerGenericEvent notifications (when run elevated)

    Designed for Windows PowerShell 5.1 without requiring the .NET SDK.
#>
[CmdletBinding()]
param(
    [int]$DurationSeconds = 20
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$csharp = @"
using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using Microsoft.Win32.SafeHandles;

public static class AcerHotkeyEventProbe
{
    private const int WH_KEYBOARD_LL = 13;
    private const int WM_KEYDOWN = 0x0100;
    private const int WM_KEYUP = 0x0101;
    private const int WM_SYSKEYDOWN = 0x0104;
    private const int WM_SYSKEYUP = 0x0105;
    private const uint WM_QUIT = 0x0012;
    private const int HidpStatusSuccess = 0x00110000;

    private delegate IntPtr LowLevelKeyboardProc(int nCode, IntPtr wParam, IntPtr lParam);

    [StructLayout(LayoutKind.Sequential)]
    private struct SP_DEVICE_INTERFACE_DATA
    {
        public uint cbSize;
        public Guid InterfaceClassGuid;
        public uint Flags;
        public IntPtr Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct HidCaps
    {
        public ushort Usage, UsagePage, InputReportByteLength, OutputReportByteLength, FeatureReportByteLength;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 17)] public ushort[] Reserved;
        public ushort NumberLinkCollectionNodes, NumberInputButtonCaps, NumberInputValueCaps, NumberInputDataIndices;
        public ushort NumberOutputButtonCaps, NumberOutputValueCaps, NumberOutputDataIndices;
        public ushort NumberFeatureButtonCaps, NumberFeatureValueCaps, NumberFeatureDataIndices;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct KBDLLHOOKSTRUCT
    {
        public uint vkCode;
        public uint scanCode;
        public uint flags;
        public uint time;
        public IntPtr dwExtraInfo;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct MSG
    {
        public IntPtr hwnd;
        public uint message;
        public IntPtr wParam;
        public IntPtr lParam;
        public uint time;
        public int x;
        public int y;
    }

    [DllImport("hid.dll", SetLastError = true)]
    private static extern void HidD_GetHidGuid(out Guid hidGuid);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_GetPreparsedData(SafeFileHandle handle, out IntPtr data);

    [DllImport("hid.dll")]
    private static extern bool HidD_FreePreparsedData(IntPtr data);

    [DllImport("hid.dll")]
    private static extern int HidP_GetCaps(IntPtr data, out HidCaps caps);

    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Auto)]
    private static extern IntPtr SetupDiGetClassDevs(ref Guid classGuid, IntPtr enumerator, IntPtr hwndParent, uint flags);

    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Auto)]
    private static extern bool SetupDiEnumDeviceInterfaces(IntPtr devInfo, IntPtr devInfoData, ref Guid guid, uint index, ref SP_DEVICE_INTERFACE_DATA data);

    [DllImport("setupapi.dll", SetLastError = true, CharSet = CharSet.Auto)]
    private static extern bool SetupDiGetDeviceInterfaceDetail(IntPtr devInfo, ref SP_DEVICE_INTERFACE_DATA data, IntPtr detail, uint size, out uint reqSize, IntPtr devInfoData);

    [DllImport("setupapi.dll", SetLastError = true)]
    private static extern bool SetupDiDestroyDeviceInfoList(IntPtr devInfo);

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Auto)]
    private static extern SafeFileHandle CreateFile(string name, uint access, uint share, IntPtr sec, uint disp, uint flags, IntPtr tmpl);

    [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
    private static extern IntPtr SetWindowsHookEx(int idHook, LowLevelKeyboardProc lpfn, IntPtr hMod, uint dwThreadId);

    [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
    private static extern bool UnhookWindowsHookEx(IntPtr hhk);

    [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
    private static extern IntPtr CallNextHookEx(IntPtr hhk, int nCode, IntPtr wParam, IntPtr lParam);

    [DllImport("kernel32.dll", CharSet = CharSet.Auto, SetLastError = true)]
    private static extern IntPtr GetModuleHandle(string lpModuleName);

    [DllImport("kernel32.dll")]
    private static extern uint GetCurrentThreadId();

    [DllImport("user32.dll")]
    private static extern bool PostThreadMessage(uint idThread, uint msg, IntPtr wParam, IntPtr lParam);

    [DllImport("user32.dll")]
    private static extern bool PeekMessage(out MSG lpMsg, IntPtr hWnd, uint wMsgFilterMin, uint wMsgFilterMax, uint wRemoveMsg);

    [DllImport("user32.dll")]
    private static extern int GetMessage(out MSG lpMsg, IntPtr hWnd, uint wMsgFilterMin, uint wMsgFilterMax);

    [DllImport("user32.dll")]
    private static extern bool TranslateMessage(ref MSG lpMsg);

    [DllImport("user32.dll")]
    private static extern IntPtr DispatchMessage(ref MSG lpMsg);

    private static string SanitizePath(string rawPath)
    {
        if (string.IsNullOrEmpty(rawPath)) return "";
        string[] parts = rawPath.Split('#');
        if (parts.Length >= 4)
        {
            parts[2] = "<REDACTED>";
            return string.Join("#", parts);
        }
        return rawPath;
    }

    private static bool IsRelevantKey(KBDLLHOOKSTRUCT k)
    {
        if (k.vkCode == 0xFF || k.vkCode == 0x00 || k.vkCode == 0x08) return true;
        if (k.scanCode == 0x75 || k.scanCode == 0x85) return true;
        if (k.vkCode >= 0x31 && k.vkCode <= 0x35) return true;
        if (k.vkCode >= 0x61 && k.vkCode <= 0x65) return true;
        if (k.vkCode == 0x52 || k.vkCode == 0x47) return true;
        return false;
    }

    public static void Run(int durationMs, ConcurrentQueue<string> log)
    {
        var start = DateTime.UtcNow;
        Func<string> ts = () => ((int)(DateTime.UtcNow - start).TotalMilliseconds).ToString().PadLeft(6);
        using var cts = new CancellationTokenSource(durationMs);

        // 1. Discover and listen on UsagePage 0x0088 and 1025174B non-exclusive HID nodes
        var hidPaths = new List<string>();
        Guid hidGuid;
        HidD_GetHidGuid(out hidGuid);
        IntPtr hDevInfo = SetupDiGetClassDevs(ref hidGuid, IntPtr.Zero, IntPtr.Zero, 0x12);
        if (hDevInfo != (IntPtr)(-1))
        {
            try
            {
                var did = new SP_DEVICE_INTERFACE_DATA();
                did.cbSize = (uint)Marshal.SizeOf(typeof(SP_DEVICE_INTERFACE_DATA));
                uint idx = 0;
                while (SetupDiEnumDeviceInterfaces(hDevInfo, IntPtr.Zero, ref hidGuid, idx++, ref did))
                {
                    uint req = 0;
                    SetupDiGetDeviceInterfaceDetail(hDevInfo, ref did, IntPtr.Zero, 0, out req, IntPtr.Zero);
                    if (req <= 4) continue;
                    IntPtr p = Marshal.AllocHGlobal((int)req);
                    try
                    {
                        Marshal.WriteInt32(p, IntPtr.Size == 8 ? 8 : 6);
                        if (!SetupDiGetDeviceInterfaceDetail(hDevInfo, ref did, p, req, out req, IntPtr.Zero))
                            continue;
                        string path = Marshal.PtrToStringAuto(new IntPtr(p.ToInt64() + 4)) ?? "";
                        if (path.EndsWith(@"\kbd", StringComparison.OrdinalIgnoreCase) ||
                            path.EndsWith(@"\mou", StringComparison.OrdinalIgnoreCase))
                            continue;
                        using var h = CreateFile(path, 0, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
                        if (h.IsInvalid || !HidD_GetPreparsedData(h, out IntPtr pp)) continue;
                        try
                        {
                            if (HidP_GetCaps(pp, out HidCaps caps) == HidpStatusSuccess &&
                                (caps.UsagePage == 0x0088 || path.IndexOf("1025174B", StringComparison.OrdinalIgnoreCase) >= 0) &&
                                caps.InputReportByteLength > 0)
                            {
                                hidPaths.Add(path);
                                log.Enqueue(string.Format("[{0} ms] HID-OPEN: {1} (UP=0x{2:X4}, U=0x{3:X4}, InLen={4})",
                                    ts(), SanitizePath(path), caps.UsagePage, caps.Usage, caps.InputReportByteLength));
                            }
                        }
                        finally { HidD_FreePreparsedData(pp); }
                    }
                    finally { Marshal.FreeHGlobal(p); }
                }
            }
            finally { SetupDiDestroyDeviceInfoList(hDevInfo); }
        }

        var tasks = new List<Task>();
        foreach (string path in hidPaths)
        {
            string p = path;
            tasks.Add(Task.Run(async () =>
            {
                using var h = CreateFile(p, 0x80000000u, 3, IntPtr.Zero, 3, 0x40000000u, IntPtr.Zero);
                if (h.IsInvalid)
                {
                    log.Enqueue(string.Format("[{0} ms] HID-ERR: {1} Win32={2}", ts(), SanitizePath(p), Marshal.GetLastWin32Error()));
                    return;
                }
                byte[] buf = new byte[256];
                try
                {
                    using var fs = new FileStream(h, FileAccess.Read, 1, true);
                    while (!cts.IsCancellationRequested)
                    {
                        int n = await fs.ReadAsync(buf, 0, buf.Length, cts.Token).ConfigureAwait(false);
                        if (n <= 0) break;
                        var hex = BitConverter.ToString(buf, 0, Math.Min(n, 16)).Replace("-", " ");
                        log.Enqueue(string.Format("[{0} ms] HID-IN: {1} [{2}]", ts(), hex, SanitizePath(p)));
                    }
                }
                catch (OperationCanceledException) { }
                catch (Exception ex)
                {
                    if (!cts.IsCancellationRequested)
                        log.Enqueue(string.Format("[{0} ms] HID-STOP: {1} ({2})", ts(), SanitizePath(p), ex.Message));
                }
            }));
        }

        // 2. WH_KEYBOARD_LL thread (non-blocking, pass-through)
        uint hookTid = 0;
        var hookReady = new ManualResetEventSlim(false);
        var hookThread = new Thread(() =>
        {
            hookTid = GetCurrentThreadId();
            PeekMessage(out _, IntPtr.Zero, 0, 0, 0);
            LowLevelKeyboardProc proc = (nCode, wParam, lParam) =>
            {
                if (nCode >= 0)
                {
                    int wp = wParam.ToInt32();
                    if (wp == WM_KEYDOWN || wp == WM_KEYUP || wp == WM_SYSKEYDOWN || wp == WM_SYSKEYUP)
                    {
                        var k = Marshal.PtrToStructure<KBDLLHOOKSTRUCT>(lParam);
                        if (IsRelevantKey(k))
                        {
                            string edge = (wp == WM_KEYUP || wp == WM_SYSKEYUP) ? "UP  " : "DOWN";
                            log.Enqueue(string.Format("[{0} ms] KBD-{1}: vk=0x{2:X2} scan=0x{3:X2} flags=0x{4:X2}",
                                ts(), edge, k.vkCode, k.scanCode, k.flags));
                        }
                    }
                }
                return CallNextHookEx(IntPtr.Zero, nCode, wParam, lParam);
            };
            IntPtr hHook = SetWindowsHookEx(WH_KEYBOARD_LL, proc, GetModuleHandle(null), 0);
            if (hHook == IntPtr.Zero)
                hHook = SetWindowsHookEx(WH_KEYBOARD_LL, proc, IntPtr.Zero, 0);
            hookReady.Set();
            while (GetMessage(out MSG msg, IntPtr.Zero, 0, 0) > 0)
            {
                TranslateMessage(ref msg);
                DispatchMessage(ref msg);
            }
            if (hHook != IntPtr.Zero) UnhookWindowsHookEx(hHook);
            GC.KeepAlive(proc);
        }) { IsBackground = true };
        hookThread.Start();
        hookReady.Wait(1000);

        // Drain queue until timeout
        while (!cts.IsCancellationRequested)
        {
            string line;
            while (log.TryDequeue(out line))
                Console.WriteLine(line);
            Thread.Sleep(50);
        }

        if (hookTid != 0) PostThreadMessage(hookTid, WM_QUIT, IntPtr.Zero, IntPtr.Zero);
        hookThread.Join(1000);
        try { Task.WaitAll(tasks.ToArray(), 1000); } catch { }
        string rem;
        while (log.TryDequeue(out rem))
            Console.WriteLine(rem);
    }
}
"@

Add-Type -TypeDefinition $csharp -Language CSharp

$queue = New-Object 'System.Collections.Concurrent.ConcurrentQueue[string]'
$wmiWatchers = @()
foreach ($cls in @('APGeEvent', 'AcerGenericEvent')) {
    try {
        $q = New-Object System.Management.EventQuery("SELECT * FROM $cls")
        $w = New-Object System.Management.ManagementEventWatcher((New-Object System.Management.ManagementScope('root\wmi')), $q)
        $sub = Register-ObjectEvent -InputObject $w -EventName EventArrived -Action {
            $evt = $Event.SourceEventArgs.NewEvent
            $raw = $evt.Properties['EventDetail'].Value
            $hex = if ($raw -is [byte[]]) { ($raw | ForEach-Object { $_.ToString('X2') }) -join ' ' } else { "$raw" }
            $Event.MessageData.Enqueue("[WMI] $($evt.__CLASS) EventDetail=$hex")
        } -MessageData $queue
        $w.Start()
        $wmiWatchers += @{ Watcher = $w; Sub = $sub }
        Write-Host "Subscribed WMI $cls"
    } catch {
        Write-Host "WMI $cls unavailable (run elevated if testing Mode/ACPI events): $($_.Exception.Message)"
    }
}

Write-Host ""
Write-Host "Listening for $DurationSeconds s..."
Write-Host "Please:"
Write-Host "  1. Tap the Predator key once"
Write-Host "  2. Hold the Predator key and press top-row '1', then release both"
Write-Host "  3. Tap the chassis Mode/Turbo key once"
Write-Host ""

try {
    [AcerHotkeyEventProbe]::Run($DurationSeconds * 1000, $queue)
} finally {
    foreach ($item in $wmiWatchers) {
        try { $item.Watcher.Stop() } catch {}
        try { $item.Watcher.Dispose() } catch {}
        try { Unregister-Event -SubscriptionId $item.Sub.Id } catch {}
    }
}
