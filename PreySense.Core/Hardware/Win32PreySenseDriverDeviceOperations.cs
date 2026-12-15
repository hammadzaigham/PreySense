using System;
using System.IO;
using System.Runtime.InteropServices;
using Microsoft.Win32;
using Microsoft.Win32.SafeHandles;

namespace PreySense.Core.Hardware;

/// <summary>
/// Status of driver service ownership.
/// </summary>
public enum DriverServiceOwnership
{
    /// <summary>
    /// Service state is unknown or unmanaged.
    /// </summary>
    Unknown,

    /// <summary>
    /// The service was already running or registered by another process (e.g. an external process).
    /// PreySense attaches to it and MUST NOT stop or delete it upon Dispose.
    /// </summary>
    ExternalAttached,

    /// <summary>
    /// The service was started or created directly by PreySense.
    /// PreySense owns the service lifecycle and should stop it upon Dispose.
    /// </summary>
    PreySenseOwned
}

/// <summary>
/// Abstraction for low-level Win32 and Service Control Manager operations.
/// Enables mock testing of driver lifecycle, service installation, start/stop, IOCTLs, and error reporting without hardware or admin rights.
/// </summary>
public interface IPreySenseDriverDeviceOperations : IDisposable
{
    bool IsOpen { get; }
    void OpenDevice(string devicePath);
    void CloseDevice();
    bool DeviceIoControl(uint ioctlCode, ReadOnlySpan<byte> inBuffer, Span<byte> outBuffer, out uint bytesReturned);
    bool ServiceExists(string serviceName);
    bool IsServiceRunning(string serviceName, out string? statusDetail);
    bool TryCreateService(string serviceName, string displayName, string binaryPath, out string? errorDetail);
    bool TryChangeServiceBinaryPath(string serviceName, string binaryPath, out string? errorDetail)
    {
        errorDetail = "The service backend does not support in-place registration repair.";
        return false;
    }
    bool TryStartService(string serviceName, out string? errorDetail);
    bool TryStopService(string serviceName, out string? errorDetail);
    bool TryDeleteService(string serviceName, out string? errorDetail);
    string? QueryServiceBinaryPath(string serviceName);
}

/// <summary>
/// Production Win32 and SCM implementation of <see cref="IPreySenseDriverDeviceOperations"/>.
/// </summary>
public sealed class Win32PreySenseDriverDeviceOperations : IPreySenseDriverDeviceOperations
{
    private const uint GENERIC_READ = 0x80000000;
    private const uint GENERIC_WRITE = 0x40000000;
    private const uint OPEN_EXISTING = 3;
    private const uint FILE_ATTRIBUTE_NORMAL = 0x80;

    private const uint SC_MANAGER_CONNECT = 0x0001;
    private const uint SC_MANAGER_CREATE_SERVICE = 0x0002;

    private const uint SERVICE_QUERY_STATUS = 0x0004;
    private const uint SERVICE_START = 0x0010;
    private const uint SERVICE_STOP = 0x0020;
    private const uint DELETE = 0x00010000;

    private const uint SERVICE_KERNEL_DRIVER = 0x00000001;
    private const uint SERVICE_DEMAND_START = 0x00000003;
    private const uint SERVICE_ERROR_NORMAL = 0x00000001;

    private const uint SERVICE_CONTROL_STOP = 0x00000001;
    private const uint SERVICE_RUNNING = 0x00000004;

    // Standard Win32 error codes
    private const int ERROR_FILE_NOT_FOUND = 2;
    private const int ERROR_ACCESS_DENIED = 5;
    private const int ERROR_GEN_FAILURE = 31;
    private const int ERROR_SERVICE_DOES_NOT_EXIST = 1060;
    private const int ERROR_SERVICE_ALREADY_RUNNING = 1056;
    private const int ERROR_SERVICE_NOT_ACTIVE = 1062;
    private const int ERROR_SERVICE_EXISTS = 1073;
    private const int ERROR_SERVICE_MARKED_FOR_DELETE = 1072;
    private const int ERROR_DRIVER_BLOCKED = 1275;
    private const int ERROR_INVALID_IMAGE_HASH = 577;

    [StructLayout(LayoutKind.Sequential)]
    private struct SERVICE_STATUS
    {
        public uint dwServiceType;
        public uint dwCurrentState;
        public uint dwControlsAccepted;
        public uint dwWin32ExitCode;
        public uint dwServiceSpecificExitCode;
        public uint dwCheckPoint;
        public uint dwWaitHint;
    }

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern SafeFileHandle CreateFile(
        string lpFileName,
        uint dwDesiredAccess,
        uint dwShareMode,
        IntPtr lpSecurityAttributes,
        uint dwCreationDisposition,
        uint dwFlagsAndAttributes,
        IntPtr hTemplateFile);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool DeviceIoControl(
        SafeFileHandle hDevice,
        uint dwIoControlCode,
        IntPtr lpInBuffer,
        uint nInBufferSize,
        IntPtr lpOutBuffer,
        uint nOutBufferSize,
        out uint lpBytesReturned,
        IntPtr lpOverlapped);

    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern IntPtr OpenSCManager(string? lpMachineName, string? lpDatabaseName, uint dwDesiredAccess);

    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern IntPtr CreateService(
        IntPtr hSCManager,
        string lpServiceName,
        string lpDisplayName,
        uint dwDesiredAccess,
        uint dwServiceType,
        uint dwStartType,
        uint dwErrorControl,
        string lpBinaryPathName,
        string? lpLoadOrderGroup,
        IntPtr lpdwTagId,
        string? lpDependencies,
        string? lpServiceStartName,
        string? lpPassword);

    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern IntPtr OpenService(IntPtr hSCManager, string lpServiceName, uint dwDesiredAccess);

    [DllImport("advapi32.dll", SetLastError = true)]
    private static extern bool QueryServiceStatus(IntPtr hService, ref SERVICE_STATUS lpServiceStatus);

    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern bool StartService(IntPtr hService, uint dwNumServiceArgs, IntPtr lpServiceArgVectors);

    [DllImport("advapi32.dll", SetLastError = true)]
    private static extern bool ControlService(IntPtr hService, uint dwControl, ref SERVICE_STATUS lpServiceStatus);

    [DllImport("advapi32.dll", SetLastError = true)]
    private static extern bool DeleteService(IntPtr hService);

    [DllImport("advapi32.dll", SetLastError = true)]
    private static extern bool CloseServiceHandle(IntPtr hSCObject);

    private SafeFileHandle? _deviceHandle;
    private bool _disposed;

    public bool IsOpen => _deviceHandle != null && !_deviceHandle.IsInvalid && !_deviceHandle.IsClosed;

    public void OpenDevice(string devicePath)
    {
        CloseDevice();

        SafeFileHandle handle = CreateFile(
            devicePath,
            GENERIC_READ | GENERIC_WRITE,
            0,
            IntPtr.Zero,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            IntPtr.Zero);

        if (handle.IsInvalid)
        {
            int err = Marshal.GetLastWin32Error();
            handle.Dispose();
            throw err switch
            {
                ERROR_FILE_NOT_FOUND => new FileNotFoundException($"Device node '{devicePath}' was not found. Win32 Error 2 (ERROR_FILE_NOT_FOUND). Ensure the driver service is running."),
                ERROR_ACCESS_DENIED => new UnauthorizedAccessException($"Access denied opening device '{devicePath}'. Win32 Error 5 (ERROR_ACCESS_DENIED). Run as Administrator."),
                _ => new InvalidOperationException($"Failed to open driver device '{devicePath}'. Win32 Error: {err}.")
            };
        }

        _deviceHandle = handle;
    }

    public void CloseDevice()
    {
        if (_deviceHandle != null)
        {
            if (!_deviceHandle.IsClosed)
            {
                _deviceHandle.Dispose();
            }
            _deviceHandle = null;
        }
    }

    public unsafe bool DeviceIoControl(uint ioctlCode, ReadOnlySpan<byte> inBuffer, Span<byte> outBuffer, out uint bytesReturned)
    {
        bytesReturned = 0;
        if (!IsOpen || _deviceHandle == null)
            return false;

        fixed (byte* pIn = inBuffer)
        fixed (byte* pOut = outBuffer)
        {
            return DeviceIoControl(
                _deviceHandle,
                ioctlCode,
                (IntPtr)pIn,
                (uint)inBuffer.Length,
                (IntPtr)pOut,
                (uint)outBuffer.Length,
                out bytesReturned,
                IntPtr.Zero);
        }
    }

    public bool ServiceExists(string serviceName)
    {
        IntPtr hSC = OpenSCManager(null, null, SC_MANAGER_CONNECT);
        if (hSC == IntPtr.Zero)
            return false;

        try
        {
            IntPtr hSvc = OpenService(hSC, serviceName, SERVICE_QUERY_STATUS);
            if (hSvc != IntPtr.Zero)
            {
                CloseServiceHandle(hSvc);
                return true;
            }
            return false;
        }
        finally
        {
            CloseServiceHandle(hSC);
        }
    }

    public bool IsServiceRunning(string serviceName, out string? statusDetail)
    {
        statusDetail = null;
        IntPtr hSC = OpenSCManager(null, null, SC_MANAGER_CONNECT);
        if (hSC == IntPtr.Zero)
        {
            int err = Marshal.GetLastWin32Error();
            statusDetail = FormatWin32ErrorMessage("OpenSCManager", err);
            return false;
        }

        try
        {
            IntPtr hSvc = OpenService(hSC, serviceName, SERVICE_QUERY_STATUS);
            if (hSvc == IntPtr.Zero)
            {
                int err = Marshal.GetLastWin32Error();
                statusDetail = FormatWin32ErrorMessage($"OpenService('{serviceName}')", err);
                return false;
            }

            try
            {
                var status = new SERVICE_STATUS();
                if (QueryServiceStatus(hSvc, ref status))
                {
                    if (status.dwCurrentState == SERVICE_RUNNING)
                    {
                        statusDetail = "Service is RUNNING";
                        return true;
                    }
                    statusDetail = $"Service state is {status.dwCurrentState} (expected RUNNING=4)";
                    return false;
                }
                statusDetail = $"QueryServiceStatus failed with error {Marshal.GetLastWin32Error()}";
                return false;
            }
            finally
            {
                CloseServiceHandle(hSvc);
            }
        }
        finally
        {
            CloseServiceHandle(hSC);
        }
    }

    public bool TryCreateService(string serviceName, string displayName, string binaryPath, out string? errorDetail)
    {
        errorDetail = null;
        IntPtr hSC = OpenSCManager(null, null, SC_MANAGER_CREATE_SERVICE | SC_MANAGER_CONNECT);
        if (hSC == IntPtr.Zero)
        {
            int err = Marshal.GetLastWin32Error();
            errorDetail = FormatWin32ErrorMessage("OpenSCManager", err);
            return false;
        }

        try
        {
            IntPtr hSvc = CreateService(
                hSC,
                serviceName,
                displayName,
                SERVICE_START | SERVICE_STOP | DELETE | SERVICE_QUERY_STATUS,
                SERVICE_KERNEL_DRIVER,
                SERVICE_DEMAND_START,
                SERVICE_ERROR_NORMAL,
                binaryPath,
                null,
                IntPtr.Zero,
                null,
                null,
                null);

            if (hSvc == IntPtr.Zero)
            {
                int err = Marshal.GetLastWin32Error();
                if (err == ERROR_SERVICE_EXISTS)
                {
                    return true;
                }
                errorDetail = FormatWin32ErrorMessage($"CreateService('{serviceName}')", err);
                return false;
            }

            CloseServiceHandle(hSvc);
            return true;
        }
        finally
        {
            CloseServiceHandle(hSC);
        }
    }

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool ChangeServiceConfig(IntPtr service, uint serviceType, uint startType,
        uint errorControl, string binaryPath, string? loadOrderGroup, IntPtr tagId,
        string? dependencies, string? account, string? password, string? displayName);

    public bool TryChangeServiceBinaryPath(string serviceName, string binaryPath, out string? errorDetail)
    {
        errorDetail = null;
        IntPtr manager = OpenSCManager(null, null, SC_MANAGER_CONNECT);
        if (manager == IntPtr.Zero)
        {
            errorDetail = FormatWin32ErrorMessage("OpenSCManager", Marshal.GetLastWin32Error());
            return false;
        }
        try
        {
            const uint changeConfig = 0x0002;
            const uint noChange = uint.MaxValue;
            IntPtr service = OpenService(manager, serviceName, changeConfig);
            if (service == IntPtr.Zero)
            {
                errorDetail = FormatWin32ErrorMessage("OpenService", Marshal.GetLastWin32Error());
                return false;
            }
            try
            {
                if (ChangeServiceConfig(service, noChange, noChange, noChange, binaryPath,
                    null, IntPtr.Zero, null, null, null, null))
                    return true;
                errorDetail = FormatWin32ErrorMessage("ChangeServiceConfig", Marshal.GetLastWin32Error());
                return false;
            }
            finally { CloseServiceHandle(service); }
        }
        finally { CloseServiceHandle(manager); }
    }

    public bool TryStartService(string serviceName, out string? errorDetail)
    {
        errorDetail = null;
        IntPtr hSC = OpenSCManager(null, null, SC_MANAGER_CONNECT);
        if (hSC == IntPtr.Zero)
        {
            int err = Marshal.GetLastWin32Error();
            errorDetail = FormatWin32ErrorMessage("OpenSCManager", err);
            return false;
        }

        try
        {
            IntPtr hSvc = OpenService(hSC, serviceName, SERVICE_START | SERVICE_QUERY_STATUS);
            if (hSvc == IntPtr.Zero)
            {
                int err = Marshal.GetLastWin32Error();
                errorDetail = FormatWin32ErrorMessage($"OpenService('{serviceName}')", err);
                return false;
            }

            try
            {
                if (!StartService(hSvc, 0, IntPtr.Zero))
                {
                    int err = Marshal.GetLastWin32Error();
                    if (err == ERROR_SERVICE_ALREADY_RUNNING)
                        return true;

                    errorDetail = FormatWin32ErrorMessage($"StartService('{serviceName}')", err);
                    return false;
                }
                return true;
            }
            finally
            {
                CloseServiceHandle(hSvc);
            }
        }
        finally
        {
            CloseServiceHandle(hSC);
        }
    }

    public bool TryStopService(string serviceName, out string? errorDetail)
    {
        errorDetail = null;
        IntPtr hSC = OpenSCManager(null, null, SC_MANAGER_CONNECT);
        if (hSC == IntPtr.Zero)
        {
            int err = Marshal.GetLastWin32Error();
            errorDetail = FormatWin32ErrorMessage("OpenSCManager", err);
            return false;
        }

        try
        {
            IntPtr hSvc = OpenService(hSC, serviceName, SERVICE_STOP | SERVICE_QUERY_STATUS);
            if (hSvc == IntPtr.Zero)
            {
                int err = Marshal.GetLastWin32Error();
                errorDetail = FormatWin32ErrorMessage($"OpenService('{serviceName}')", err);
                return false;
            }

            try
            {
                var status = new SERVICE_STATUS();
                if (!ControlService(hSvc, SERVICE_CONTROL_STOP, ref status))
                {
                    int err = Marshal.GetLastWin32Error();
                    if (err == ERROR_SERVICE_NOT_ACTIVE)
                        return true;

                    errorDetail = FormatWin32ErrorMessage($"ControlService('{serviceName}', STOP)", err);
                    return false;
                }
                return true;
            }
            finally
            {
                CloseServiceHandle(hSvc);
            }
        }
        finally
        {
            CloseServiceHandle(hSC);
        }
    }

    public bool TryDeleteService(string serviceName, out string? errorDetail)
    {
        errorDetail = null;
        IntPtr hSC = OpenSCManager(null, null, SC_MANAGER_CONNECT);
        if (hSC == IntPtr.Zero)
        {
            int err = Marshal.GetLastWin32Error();
            errorDetail = FormatWin32ErrorMessage("OpenSCManager", err);
            return false;
        }

        try
        {
            IntPtr hSvc = OpenService(hSC, serviceName, DELETE);
            if (hSvc == IntPtr.Zero)
            {
                int err = Marshal.GetLastWin32Error();
                if (err == ERROR_SERVICE_DOES_NOT_EXIST)
                    return true;

                errorDetail = FormatWin32ErrorMessage($"OpenService('{serviceName}', DELETE)", err);
                return false;
            }

            try
            {
                if (!DeleteService(hSvc))
                {
                    int err = Marshal.GetLastWin32Error();
                    if (err == ERROR_SERVICE_MARKED_FOR_DELETE)
                        return true;

                    errorDetail = FormatWin32ErrorMessage($"DeleteService('{serviceName}')", err);
                    return false;
                }
                return true;
            }
            finally
            {
                CloseServiceHandle(hSvc);
            }
        }
        finally
        {
            CloseServiceHandle(hSC);
        }
    }

    public string? QueryServiceBinaryPath(string serviceName)
    {
        try
        {
            using var key = Registry.LocalMachine.OpenSubKey($@"SYSTEM\CurrentControlSet\Services\{serviceName}");
            if (key == null)
                return null;

            object? rawVal = key.GetValue("ImagePath");
            if (rawVal is string s && !string.IsNullOrWhiteSpace(s))
            {
                if (s.StartsWith(@"\??\"))
                    s = s.Substring(4);
                return s.Trim('"');
            }
        }
        catch
        {
            // Ignore registry read permission issues if restricted
        }

        return null;
    }

    private static string FormatWin32ErrorMessage(string operation, int errorCode)
    {
        return errorCode switch
        {
            ERROR_ACCESS_DENIED => $"{operation} failed with Win32 Error 5 (ERROR_ACCESS_DENIED). Run PreySense as Administrator.",
            ERROR_FILE_NOT_FOUND => $"{operation} failed with Win32 Error 2 (ERROR_FILE_NOT_FOUND). The driver file was not found. PreySense will try to re-extract PreySenseDriver.sys under %ProgramData%\\PreySense\\Drivers and recreate the service; run as Administrator if that fails.",
            ERROR_GEN_FAILURE => $"{operation} failed with Win32 Error 31 (ERROR_GEN_FAILURE). Windows or an active security/kernel filter rejected driver initialization. PreySense will use EC/WMI telemetry fallbacks where supported.",
            ERROR_SERVICE_DOES_NOT_EXIST => $"{operation} failed with Win32 Error 1060 (ERROR_SERVICE_DOES_NOT_EXIST).",
            ERROR_DRIVER_BLOCKED => $"{operation} failed with Win32 Error 1275 (ERROR_DRIVER_BLOCKED). Windows blocked the driver.",
            ERROR_INVALID_IMAGE_HASH => $"{operation} failed with Win32 Error 577 (ERROR_INVALID_IMAGE_HASH). Windows signature verification failed for this driver.",
            _ => $"{operation} failed with Win32 Error {errorCode}."
        };
    }

    public void Dispose()
    {
        if (!_disposed)
        {
            CloseDevice();
            _disposed = true;
        }
    }
}
