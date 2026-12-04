<#
.SYNOPSIS
    Read-only HID descriptor diagnostic utility for Acer/ENE lighting controllers.

.DESCRIPTION
    Enumerates Windows HID device interfaces using SetupDi and hid.dll and prints
    collection capabilities, UsagePage/Usage IDs, Feature/Input/Output report lengths,
    and Feature ValueCaps (Report IDs and field widths) without sending any
    HidD_SetFeature or output writes.

    On UsagePage 0xFF5A collections that advertise Feature Report 0xA1, performs a
    single read-only HidD_GetFeature(0xA1) to list advertised lighting targets.

    Designed to run on stock Windows PowerShell 5.1 or PowerShell 7+ without
    requiring the .NET SDK.

.PARAMETER Filter
    Optional substring filters for HID paths (case-insensitive).
    Defaults to: ENEK5130, 1025174B, PID_667B, PID_0117, PID_BA51.

.PARAMETER All
    Include all HID collections on the system (including non-matching paths).

.PARAMETER OutputJson
    Optional file path to save the structured JSON report.
#>
[CmdletBinding()]
param(
    [string[]]$Filter = @('ENEK5130', '1025174B', 'PID_667B', 'PID_0117', 'PID_BA51'),
    [switch]$All,
    [string]$OutputJson
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$csharp = @"
using System;
using System.Collections.Generic;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using Microsoft.Win32.SafeHandles;

public sealed class HidFeatureFieldInfo
{
    public string ReportId { get; set; }
    public string UsagePage { get; set; }
    public string Usage { get; set; }
    public bool IsRange { get; set; }
    public int BitSize { get; set; }
    public int ReportCount { get; set; }
}

public sealed class HidCollectionReport
{
    public int EnumerationIndex { get; set; }
    public string SanitizedPath { get; set; }
    public bool OpenSucceeded { get; set; }
    public int OpenWin32Error { get; set; }
    public string VendorId { get; set; }
    public string ProductId { get; set; }
    public string VersionNumber { get; set; }
    public string UsagePage { get; set; }
    public string Usage { get; set; }
    public int InputReportByteLength { get; set; }
    public int OutputReportByteLength { get; set; }
    public int FeatureReportByteLength { get; set; }
    public int FeatureValueCapsCount { get; set; }
    public int FeatureButtonCapsCount { get; set; }
    public List<string> FeatureReportIds { get; set; }
    public List<HidFeatureFieldInfo> FeatureFields { get; set; }
    public bool HasReportA1 { get; set; }
    public bool HasReportA2 { get; set; }
    public bool HasReportA3 { get; set; }
    public bool HasReportA4 { get; set; }
    public string ReadOnlyReportA1Hex { get; set; }
    public List<string> AdvertisedTargets { get; set; }
    public int ReportA1Win32Error { get; set; }
    public string LampArrayAttributesReportId { get; set; }
    public int LampArrayAttributesWin32Error { get; set; }
    public Dictionary<string, uint> LampArrayAttributes { get; set; }
}

public static class PreySenseHidDiagnostic
{
    private static void ReadLampArrayAttributes(SafeFileHandle handle, IntPtr preparsed,
        ushort usagePage, HidCollectionReport collection)
    {
        // Require the complete six-field LampArray attributes descriptor before querying.
        // The mirrored vendor page may return different data, so keep it as evidence only.
        var groups = collection.FeatureFields.GroupBy(f => f.ReportId);
        foreach (var group in groups)
        {
            bool matches = Enumerable.Range(3, 6).All(usage => group.Any(f =>
                f.UsagePage == string.Format("0x{0:X4}", usagePage) &&
                f.Usage == string.Format("0x{0:X4}", usage) && !f.IsRange &&
                f.ReportCount == 1 && f.BitSize == (usage == 3 ? 16 : 32)));
            if (!matches) continue;

            byte id = Convert.ToByte(group.Key.Substring(2), 16);
            collection.LampArrayAttributesReportId = group.Key;
            byte[] report = new byte[collection.FeatureReportByteLength];
            report[0] = id;
            if (!HidD_GetFeature(handle, report, report.Length))
            {
                collection.LampArrayAttributesWin32Error = Marshal.GetLastWin32Error();
                return;
            }

            if (report[0] != id) return;
            string[] names = { "LampCount", "WidthMicrometers", "HeightMicrometers",
                "DepthMicrometers", "ArrayKind", "MinUpdateIntervalMicroseconds" };
            var values = new Dictionary<string, uint>();
            for (int index = 0; index < names.Length; index++)
            {
                uint value;
                if (HidP_GetUsageValue(2, usagePage, 0, (ushort)(index + 3),
                    out value, preparsed, report, (uint)report.Length) < 0) return;
                values.Add(names[index], value);
            }
            collection.LampArrayAttributes = values;
            return;
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct SP_DEVICE_INTERFACE_DATA
    {
        public uint cbSize;
        public Guid InterfaceClassGuid;
        public uint Flags;
        public IntPtr Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct HIDD_ATTRIBUTES
    {
        public uint Size;
        public ushort VendorID;
        public ushort ProductID;
        public ushort VersionNumber;
    }

    [DllImport("hid.dll", SetLastError = true)]
    private static extern void HidD_GetHidGuid(out Guid hidGuid);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_GetAttributes(SafeFileHandle handle, ref HIDD_ATTRIBUTES attrs);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_GetPreparsedData(SafeFileHandle handle, out IntPtr data);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_FreePreparsedData(IntPtr data);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern int HidP_GetCaps(IntPtr data, [Out] byte[] caps);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern int HidP_GetValueCaps(int reportType, [Out] byte[] valueCaps, ref ushort valueCapsLength, IntPtr data);

    [DllImport("hid.dll")]
    private static extern int HidP_GetUsageValue(int reportType, ushort usagePage, ushort linkCollection,
        ushort usage, out uint value, IntPtr data, byte[] report, uint reportLength);

    [DllImport("hid.dll", SetLastError = true)]
    private static extern bool HidD_GetFeature(SafeFileHandle handle, [In, Out] byte[] report, int length);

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

    private static string SanitizePath(string rawPath)
    {
        if (string.IsNullOrEmpty(rawPath)) return "";
        // Preserve bus, hardware/VID/PID/MI/Col tokens and interface GUID; redact instance segment (#...#)
        string[] parts = rawPath.Split('#');
        if (parts.Length >= 4)
        {
            parts[2] = "<INSTANCE_REDACTED>";
            return string.Join("#", parts);
        }
        return rawPath;
    }

    private static bool MatchesAnyFilter(string path, string[] filters, bool includeAll)
    {
        if (includeAll) return true;
        if (filters == null || filters.Length == 0) return true;
        foreach (string f in filters)
        {
            if (!string.IsNullOrEmpty(f) && path.IndexOf(f, StringComparison.OrdinalIgnoreCase) >= 0)
                return true;
        }
        return false;
    }

    public static List<HidCollectionReport> Enumerate(string[] filters, bool includeAll)
    {
        var results = new List<HidCollectionReport>();
        Guid hidGuid;
        HidD_GetHidGuid(out hidGuid);
        IntPtr hDevInfo = SetupDiGetClassDevs(ref hidGuid, IntPtr.Zero, IntPtr.Zero, 0x12);
        if (hDevInfo == (IntPtr)(-1)) return results;

        try
        {
            var did = new SP_DEVICE_INTERFACE_DATA();
            did.cbSize = (uint)Marshal.SizeOf(typeof(SP_DEVICE_INTERFACE_DATA));
            uint index = 0;
            while (SetupDiEnumDeviceInterfaces(hDevInfo, IntPtr.Zero, ref hidGuid, index, ref did))
            {
                int currentIdx = (int)index;
                index++;

                uint reqSize = 0;
                SetupDiGetDeviceInterfaceDetail(hDevInfo, ref did, IntPtr.Zero, 0, out reqSize, IntPtr.Zero);
                if (reqSize <= 4) continue;

                IntPtr pDetail = Marshal.AllocHGlobal((int)reqSize);
                try
                {
                    Marshal.WriteInt32(pDetail, IntPtr.Size == 8 ? 8 : 6);
                    if (!SetupDiGetDeviceInterfaceDetail(hDevInfo, ref did, pDetail, reqSize, out reqSize, IntPtr.Zero))
                        continue;

                    IntPtr pPath = new IntPtr(pDetail.ToInt64() + 4);
                    string path = Marshal.PtrToStringAuto(pPath) ?? "";

                    bool filterMatch = MatchesAnyFilter(path, filters, includeAll);

                    var item = new HidCollectionReport();
                    item.EnumerationIndex = currentIdx;
                    item.SanitizedPath = SanitizePath(path);
                    item.FeatureReportIds = new List<string>();
                    item.FeatureFields = new List<HidFeatureFieldInfo>();
                    item.AdvertisedTargets = new List<string>();

                    using (SafeFileHandle handle = CreateFile(path, 0, 3, IntPtr.Zero, 3, 0, IntPtr.Zero))
                    {
                        if (handle.IsInvalid)
                        {
                            item.OpenSucceeded = false;
                            item.OpenWin32Error = Marshal.GetLastWin32Error();
                            if (filterMatch) results.Add(item);
                            continue;
                        }

                        item.OpenSucceeded = true;

                        var attrs = new HIDD_ATTRIBUTES();
                        attrs.Size = (uint)Marshal.SizeOf(typeof(HIDD_ATTRIBUTES));
                        if (HidD_GetAttributes(handle, ref attrs))
                        {
                            item.VendorId = string.Format("0x{0:X4}", attrs.VendorID);
                            item.ProductId = string.Format("0x{0:X4}", attrs.ProductID);
                            item.VersionNumber = string.Format("0x{0:X4}", attrs.VersionNumber);
                        }

                        bool isVendorLightingPage = false;
                        IntPtr pp;
                        if (HidD_GetPreparsedData(handle, out pp))
                        {
                            try
                            {
                                byte[] caps = new byte[64];
                                if (HidP_GetCaps(pp, caps) >= 0)
                                {
                                    ushort usage = BitConverter.ToUInt16(caps, 0);
                                    ushort usagePage = BitConverter.ToUInt16(caps, 2);
                                    item.Usage = string.Format("0x{0:X4}", usage);
                                    item.UsagePage = string.Format("0x{0:X4}", usagePage);
                                    item.InputReportByteLength = BitConverter.ToUInt16(caps, 4);
                                    item.OutputReportByteLength = BitConverter.ToUInt16(caps, 6);
                                    item.FeatureReportByteLength = BitConverter.ToUInt16(caps, 8);
                                    item.FeatureButtonCapsCount = BitConverter.ToUInt16(caps, 58);
                                    item.FeatureValueCapsCount = BitConverter.ToUInt16(caps, 60);

                                    if (usagePage == 0xFF5A || usagePage == 0xFF01 || usagePage == 0xFF02)
                                        isVendorLightingPage = true;

                                    if (!filterMatch && !isVendorLightingPage)
                                        continue;

                                    if (item.FeatureValueCapsCount > 0 && item.FeatureValueCapsCount <= 256)
                                    {
                                        ushort count = (ushort)item.FeatureValueCapsCount;
                                        byte[] vc = new byte[count * 72];
                                        if (HidP_GetValueCaps(2, vc, ref count, pp) >= 0)
                                        {
                                            var reportIds = new HashSet<byte>();
                                            for (int i = 0; i < count; i++)
                                            {
                                                int o = i * 72;
                                                ushort fieldUp = BitConverter.ToUInt16(vc, o);
                                                byte rid = vc[o + 2];
                                                bool isRange = vc[o + 12] != 0;
                                                ushort bitSize = BitConverter.ToUInt16(vc, o + 18);
                                                ushort rptCount = BitConverter.ToUInt16(vc, o + 20);
                                                ushort usageMin = BitConverter.ToUInt16(vc, o + 56);
                                                ushort usageMax = BitConverter.ToUInt16(vc, o + 58);

                                                reportIds.Add(rid);
                                                if (rid == 0xA1) item.HasReportA1 = true;
                                                if (rid == 0xA2) item.HasReportA2 = true;
                                                if (rid == 0xA3) item.HasReportA3 = true;
                                                if (rid == 0xA4) item.HasReportA4 = true;

                                                var fi = new HidFeatureFieldInfo();
                                                fi.ReportId = string.Format("0x{0:X2}", rid);
                                                fi.UsagePage = string.Format("0x{0:X4}", fieldUp);
                                                fi.IsRange = isRange;
                                                fi.Usage = isRange
                                                    ? string.Format("0x{0:X4}..0x{1:X4}", usageMin, usageMax)
                                                    : string.Format("0x{0:X4}", usageMin);
                                                fi.BitSize = bitSize;
                                                fi.ReportCount = rptCount;
                                                item.FeatureFields.Add(fi);
                                            }
                                            var sorted = new List<byte>(reportIds);
                                            sorted.Sort();
                                            foreach (byte r in sorted)
                                                item.FeatureReportIds.Add(string.Format("0x{0:X2}", r));
                                        }
                                    }

                                    if ((usagePage == 0x0059 || usagePage == 0xFF59) &&
                                        item.Usage == "0x0001" && item.FeatureReportByteLength == 51)
                                    {
                                        ReadLampArrayAttributes(handle, pp, usagePage, item);
                                    }

                                    // Strictly read-only A1 query on 0xFF5A collections
                                    if (usagePage == 0xFF5A && item.FeatureReportByteLength >= 2 && item.FeatureReportByteLength <= 4096)
                                    {
                                        byte[] buf = new byte[item.FeatureReportByteLength];
                                        buf[0] = 0xA1;
                                        if (HidD_GetFeature(handle, buf, buf.Length))
                                        {
                                            item.ReadOnlyReportA1Hex = BitConverter.ToString(buf);
                                            if (buf[0] == 0xA1 && buf[1] <= buf.Length - 2)
                                            {
                                                for (int t = 0; t < buf[1]; t++)
                                                    item.AdvertisedTargets.Add(string.Format("0x{0:X2}", buf[2 + t]));
                                            }
                                        }
                                        else
                                        {
                                            item.ReportA1Win32Error = Marshal.GetLastWin32Error();
                                        }
                                    }
                                }
                            }
                            finally
                            {
                                HidD_FreePreparsedData(pp);
                            }
                        }

                        if (filterMatch || isVendorLightingPage)
                            results.Add(item);
                    }
                }
                finally
                {
                    Marshal.FreeHGlobal(pDetail);
                }
            }
        }
        finally
        {
            SetupDiDestroyDeviceInfoList(hDevInfo);
        }

        return results;
    }
}
"@

if (-not ('PreySenseHidDiagnostic' -as [type])) {
    Add-Type -TypeDefinition $csharp -Language CSharp
}

$cs = Get-CimInstance -ClassName Win32_ComputerSystem -ErrorAction SilentlyContinue
$bios = Get-CimInstance -ClassName Win32_BIOS -ErrorAction SilentlyContinue
$collections = [PreySenseHidDiagnostic]::Enumerate($Filter, [bool]$All)

$enekAll = @($collections | Where-Object { $_.SanitizedPath -match 'ENEK5130' })
$firstEnek = if ($enekAll.Count -gt 0) { $enekAll[0] } else { $null }
$ff5aEnek = @($enekAll | Where-Object { $_.UsagePage -eq '0xFF5A' -and $_.HasReportA4 })

$report = [ordered]@{
    GeneratedUtc           = (Get-Date).ToUniversalTime().ToString('o')
    ReadOnly               = $true
    SystemModel            = if ($cs) { $cs.Model } else { 'Unknown' }
    BiosVersion            = if ($bios) { $bios.SMBIOSBIOSVersion } else { 'Unknown' }
    CollectionCount        = $collections.Count
    EnekCollectionCount    = $enekAll.Count
    EnekFirstMatchIndex    = if ($firstEnek) { $firstEnek.EnumerationIndex } else { $null }
    EnekFirstMatchUsagePage = if ($firstEnek) { $firstEnek.UsagePage } else { $null }
    EnekFirstMatchHasA4    = if ($firstEnek) { $firstEnek.HasReportA4 } else { $false }
    EnekFf5aA4Count        = $ff5aEnek.Count
    Collections            = $collections
}

Write-Host "=== PreySense Read-Only HID Lighting Diagnostic ==="
Write-Host ("Model: {0} | BIOS: {1}" -f $report.SystemModel, $report.BiosVersion)
Write-Host ("Matched HID collections: {0} (ENEK5130 collections: {1}, FF5A+A4: {2})" -f $report.CollectionCount, $report.EnekCollectionCount, $report.EnekFf5aA4Count)
Write-Host ""

foreach ($c in $collections) {
    Write-Host ("[{0}] {1}" -f $c.EnumerationIndex, $c.SanitizedPath)
    if (-not $c.OpenSucceeded) {
        Write-Host ("    Open failed (Win32 {0})" -f $c.OpenWin32Error)
        continue
    }
    Write-Host ("    VID={0} PID={1} Ver={2} | UsagePage={3} Usage={4}" -f $c.VendorId, $c.ProductId, $c.VersionNumber, $c.UsagePage, $c.Usage)
    Write-Host ("    Lengths: In={0} Out={1} Feat={2} | FeatValCaps={3} FeatBtnCaps={4}" -f $c.InputReportByteLength, $c.OutputReportByteLength, $c.FeatureReportByteLength, $c.FeatureValueCapsCount, $c.FeatureButtonCapsCount)
    if ($c.FeatureReportIds.Count -gt 0) {
        Write-Host ("    Feature Report IDs: {0}" -f ($c.FeatureReportIds -join ', '))
    }
    if ($c.ReadOnlyReportA1Hex) {
        Write-Host ("    GetFeature(0xA1): {0} | Targets: {1}" -f $c.ReadOnlyReportA1Hex, ($c.AdvertisedTargets -join ', '))
    } elseif ($c.ReportA1Win32Error -ne 0) {
        Write-Host ("    GetFeature(0xA1) failed: Win32 {0}" -f $c.ReportA1Win32Error)
    }
}

if ($OutputJson) {
    $report | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $OutputJson -Encoding UTF8
    Write-Host ""
    Write-Host ("Saved JSON report to: {0}" -f $OutputJson)
}
