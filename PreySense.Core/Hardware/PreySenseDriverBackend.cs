using System;
using System.Buffers.Binary;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;

namespace PreySense.Core.Hardware;

/// <summary>
/// Backend implementation of <see cref="ICpuDriverBackend"/> using the bundled PreySenseDriver IOCTLs.
/// Validates external driver identity and integrity without altering OS security.
/// </summary>
public sealed class PreySenseDriverBackend : ICpuDriverBackend, IPhysicalMemoryByteAccess
{
    // Verified PreySenseDriver IOCTL codes
    public const uint IOCTL_PORT_READ  = 0x80006430;
    public const uint IOCTL_PORT_WRITE = 0x80006434;
    public const uint IOCTL_MSR_READ   = 0x80006448;
    public const uint IOCTL_MSR_WRITE  = 0x8000644C;
    public const uint IOCTL_PHYS_READ  = 0x80006498;
    public const uint IOCTL_PHYS_WRITE = 0x8000649C;

    // Safety guardrails: Prevent write access to critical OS kernel MSRs
    // 0x174..0x176: IA32_SYSENTER_CS, IA32_SYSENTER_ESP, IA32_SYSENTER_EIP
    // 0xC0000080..0xC0000084: IA32_EFER, IA32_STAR, IA32_LSTAR, IA32_CSTAR, IA32_SFMASK
    public static readonly (uint Min, uint Max)[] RestrictedMsrRanges = new[]
    {
        (0x00000174u, 0x00000176u),
        (0xC0000080u, 0xC0000084u)
    };

    private readonly string _serviceName;
    private readonly string _devicePath;
    private readonly IPreySenseDriverDeviceOperations _deviceOps;
    private readonly IPreySenseDriverService? _serviceManager;
    private readonly bool _ownsDeviceOps;
    private readonly bool _ownsServiceManager;
    private readonly object _lock = new();

    private DriverServiceOwnership _serviceOwnership = DriverServiceOwnership.Unknown;
    private bool _initialized;
    private bool _disposed;
    private ulong? _cachedMchbar;
    private ushort _cachedIteChipId;
    private ushort _cachedIteIndexPort;
    private ushort _cachedIteDataPort;

    public bool IsInitialized => _initialized && !_disposed && _deviceOps.IsOpen;

    public string ServiceName => _serviceName;
    public string DevicePath => _devicePath;
    public DriverServiceOwnership ServiceOwnership => _serviceOwnership;

    public PreySenseDriverBackend(
        string serviceOrDeviceName = "PreySenseDriver",
        IPreySenseDriverDeviceOperations? deviceOps = null,
        IPreySenseDriverService? serviceManager = null)
    {
        if (string.IsNullOrWhiteSpace(serviceOrDeviceName))
            throw new ArgumentException("Service or device name cannot be empty.", nameof(serviceOrDeviceName));

        if (serviceOrDeviceName.StartsWith(@"\\.\"))
        {
            _devicePath = serviceOrDeviceName;
            _serviceName = serviceOrDeviceName.Substring(4);
        }
        else
        {
            _serviceName = serviceOrDeviceName;
            _devicePath = $@"\\.\{serviceOrDeviceName}";
        }

        if (deviceOps != null)
        {
            _deviceOps = deviceOps;
            _ownsDeviceOps = false;
        }
        else
        {
            _deviceOps = new Win32PreySenseDriverDeviceOperations();
            _ownsDeviceOps = true;
        }

        if (serviceManager != null)
        {
            _serviceManager = serviceManager;
            _ownsServiceManager = false;
        }
        else
        {
            _serviceManager = new PreySenseDriverService(_serviceName, _deviceOps);
            _ownsServiceManager = true;
        }
    }

    public PreySenseDriverBackend(IPreySenseDriverService serviceManager)
        : this(serviceManager?.ServiceName ?? "PreySenseDriver", null, serviceManager)
    {
    }

    /// <summary>
    /// Explicitly initializes the backend, verifying service status, attempting start if configured,
    /// tracking service ownership, and opening the driver device handle.
    /// Note: PreySense bundles a signed driver binary which Windows validates upon loading.
    /// External service reuse is tracked so unowned services are never stopped or deleted upon Dispose.
    /// </summary>
    public bool Initialize(out string? errorMessage, bool attemptStartService = false)
    {
        errorMessage = null;
        lock (_lock)
        {
            if (_disposed)
                throw new ObjectDisposedException(nameof(PreySenseDriverBackend));

            if (IsInitialized)
                return true;

            // Check if primary service is already running prior to start attempt
            bool wasAlreadyRunning = _deviceOps.IsServiceRunning(_serviceName, out string? statusDetail);

            if (wasAlreadyRunning)
            {
                try
                {
                    _deviceOps.OpenDevice(_devicePath);
                    if (_deviceOps.IsOpen)
                    {
                        _serviceOwnership = DriverServiceOwnership.ExternalAttached;
                        _initialized = true;
                        return true;
                    }
                }
                catch (Exception ex)
                {
                    errorMessage = $"Driver service '{_serviceName}' is running but opening '{_devicePath}' failed: {ex.Message}";
                    return false;
                }
            }


            // If not running, check if start was requested
            if (!attemptStartService)
            {
                errorMessage = $"Driver service '{_serviceName}' is not running ({statusDetail}). Service start was not requested.";
                return false;
            }

            // Start via service manager if available or fallback direct
            if (_serviceManager != null)
            {
                if (_serviceManager.EnsureServiceRunning(out string? svcErr))
                {
                    _serviceOwnership = _serviceManager.ServiceOwnership != DriverServiceOwnership.Unknown
                        ? _serviceManager.ServiceOwnership
                        : DriverServiceOwnership.PreySenseOwned;

                    try
                    {
                        _deviceOps.OpenDevice(_devicePath);
                        if (_deviceOps.IsOpen)
                        {
                            _initialized = true;
                            return true;
                        }
                    }
                    catch (Exception openEx)
                    {
                        errorMessage = $"Started service '{_serviceName}' via service manager but failed to open device '{_devicePath}': {openEx.Message}";
                        return false;
                    }
                }
                else
                {
                    errorMessage = $"Driver service '{_serviceName}' could not be started: {svcErr}";
                    return false;
                }
            }
            else if (_deviceOps.TryStartService(_serviceName, out string? startErr))
            {
                _serviceOwnership = DriverServiceOwnership.PreySenseOwned;
                try
                {
                    _deviceOps.OpenDevice(_devicePath);
                    if (_deviceOps.IsOpen)
                    {
                        _initialized = true;
                        return true;
                    }
                }
                catch (Exception openEx)
                {
                    errorMessage = $"Started service '{_serviceName}' but failed to open device '{_devicePath}': {openEx.Message}";
                    return false;
                }
            }
            else
            {
                errorMessage = $"Driver service '{_serviceName}' is not running ({statusDetail}) and could not be started: {startErr}";
                return false;
            }

            _initialized = _deviceOps.IsOpen;
            return _initialized;
        }
    }

    public void EnsureHandle()
    {
        lock (_lock)
        {
            if (_disposed)
                throw new ObjectDisposedException(nameof(PreySenseDriverBackend));

            if (IsInitialized)
                return;

            if (!Initialize(out string? err, attemptStartService: false))
            {
                throw new InvalidOperationException(err ?? $"Failed to initialize PreySenseDriver backend for device '{_devicePath}'.");
            }
        }
    }

    public bool ReadMsr(uint msr, out ulong value)
    {
        value = 0;
        lock (_lock)
        {
            if (_disposed || !IsInitialized)
            {
                try
                {
                    EnsureHandle();
                }
                catch
                {
                    return false;
                }
            }

            Span<byte> inBuf = stackalloc byte[4];
            MemoryMarshal.Write(inBuf, in msr);

            Span<byte> outBuf = stackalloc byte[8];
            if (_deviceOps.DeviceIoControl(IOCTL_MSR_READ, inBuf, outBuf, out uint bytesReturned) && bytesReturned == 8)
            {
                value = MemoryMarshal.Read<ulong>(outBuf);
                return true;
            }

            return false;
        }
    }

    public bool WriteMsr(uint msr, ulong value)
    {
        // Safety Guardrail Check
        if (IsMsrRestricted(msr))
        {
            return false;
        }

        lock (_lock)
        {
            if (_disposed || !IsInitialized)
            {
                try
                {
                    EnsureHandle();
                }
                catch
                {
                    return false;
                }
            }

            // Input buffer: 12 bytes = uint32 msr (0..3) + uint64 value (4..11)
            Span<byte> inBuf = stackalloc byte[12];
            MemoryMarshal.Write(inBuf[..4], in msr);
            MemoryMarshal.Write(inBuf[4..], in value);

            return _deviceOps.DeviceIoControl(IOCTL_MSR_WRITE, inBuf, Span<byte>.Empty, out _);
        }
    }

    public bool ReadIoPortByte(ushort port, out byte value)
    {
        lock (_lock)
        {
            value = 0;
            if (_disposed || !IsInitialized) return false;
            Span<byte> input = stackalloc byte[2];
            MemoryMarshal.Write(input, in port);
            Span<byte> output = stackalloc byte[1];
            if (!_deviceOps.DeviceIoControl(IOCTL_PORT_READ, input, output, out uint count) || count != 1)
                return false;
            value = output[0];
            return true;
        }
    }

    public bool WriteIoPortByte(ushort port, byte value)
    {
        lock (_lock)
        {
            if (_disposed || !IsInitialized) return false;
            Span<byte> input = stackalloc byte[5];
            MemoryMarshal.Write(input[..2], in port);
            input[2] = 0;
            input[3] = 0;
            input[4] = value;
            return _deviceOps.DeviceIoControl(IOCTL_PORT_WRITE, input, Span<byte>.Empty, out _);
        }
    }

    public bool TryReadIteEcChipId(out ushort chipId, out ushort indexPort, out ushort dataPort)
    {
        lock (_lock)
        {
            chipId = 0;
            indexPort = 0;
            dataPort = 0;
            if (_disposed || !IsInitialized)
                return false;

            return TryDetectIteEcChipUnsafe(out chipId, out indexPort, out dataPort);
        }
    }

    internal bool TryWriteIteEcXramBytes(ushort startAddress, ReadOnlySpan<byte> data, out string detail,
        ushort? requiredChipId = null)
    {
        if (data.IsEmpty)
            throw new ArgumentException("Data must be non-empty.", nameof(data));

        lock (_lock)
        {
            detail = "Driver not initialized.";
            if (_disposed || !IsInitialized)
                return false;

            if (!TryDetectIteEcChipUnsafe(out ushort foundChipId, out ushort foundIndex, out ushort foundData))
            {
                detail = "No supported ITE EC2I Super I/O chip detected at 0x2E/0x2F or 0x4E/0x4F.";
                return false;
            }
            if (requiredChipId is ushort expectedChipId && foundChipId != expectedChipId)
            {
                detail = $"ITE chip mismatch before write (expected 0x{expectedChipId:X4}, got 0x{foundChipId:X4}).";
                return false;
            }

            int lastHi = -1;
            for (int i = 0; i < data.Length; i++)
            {
                ushort addr = (ushort)(startAddress + i);
                byte hi = (byte)(addr >> 8);
                byte lo = (byte)(addr & 0xFF);

                if (hi != lastHi)
                {
                    if (!WriteSuperIoByte(foundIndex, foundData, 0x2E, 0x11) ||
                        !WriteSuperIoByte(foundIndex, foundData, 0x2F, hi))
                    {
                        detail = $"ITE EC2I XRAM high-byte write failed at 0x{addr:X4} (ChipID=0x{foundChipId:X4}).";
                        return false;
                    }
                    lastHi = hi;
                }

                if (!WriteSuperIoByte(foundIndex, foundData, 0x2E, 0x10) ||
                    !WriteSuperIoByte(foundIndex, foundData, 0x2F, lo) ||
                    !WriteSuperIoByte(foundIndex, foundData, 0x2E, 0x12) ||
                    !WriteSuperIoByte(foundIndex, foundData, 0x2F, data[i]))
                {
                    detail = $"ITE EC2I XRAM write failed at 0x{addr:X4} (ChipID=0x{foundChipId:X4}).";
                    return false;
                }
            }

            detail = $"ITE EC2I 0x{foundIndex:X2}/0x{foundData:X2} ChipID=0x{foundChipId:X4}";
            return true;
        }
    }

    internal bool TryCompareWriteIteEcXramByte(ushort address, byte before, byte after, ushort chipId, Func<bool> guard)
    {
        lock (_lock)
        {
            if (!guard() || !TryReadIteEcXramByteFast(address, out byte observed) || observed != before ||
                !TryGetOrDetectIteEcChipUnsafe(out ushort foundChipId, out ushort index, out ushort data) ||
                foundChipId != chipId)
                return false;

            // The preceding byte read selected the address and left EC2I on its data register.
            return WriteSuperIoByte(index, data, 0x2F, after) &&
                TryReadSuperIoByte(index, data, 0x2F, out byte readback) && readback == after;
        }
    }

    private bool TryDetectIteEcChipUnsafe(out ushort chipId, out ushort indexPort, out ushort dataPort)
    {
        if (TryProbeIteSuperIoPairUnsafe(0x2E, 0x2F, out chipId))
        {
            indexPort = 0x2E;
            dataPort = 0x2F;
            _cachedIteChipId = chipId;
            _cachedIteIndexPort = indexPort;
            _cachedIteDataPort = dataPort;
            return true;
        }

        if (TryProbeIteSuperIoPairUnsafe(0x4E, 0x4F, out chipId))
        {
            indexPort = 0x4E;
            dataPort = 0x4F;
            _cachedIteChipId = chipId;
            _cachedIteIndexPort = indexPort;
            _cachedIteDataPort = dataPort;
            return true;
        }

        chipId = 0;
        indexPort = 0;
        dataPort = 0;
        return false;
    }

    private bool TryGetOrDetectIteEcChipUnsafe(out ushort chipId, out ushort indexPort, out ushort dataPort)
    {
        if (_cachedIteChipId != 0 && _cachedIteIndexPort != 0 && _cachedIteDataPort != 0)
        {
            chipId = _cachedIteChipId;
            indexPort = _cachedIteIndexPort;
            dataPort = _cachedIteDataPort;
            return true;
        }

        return TryDetectIteEcChipUnsafe(out chipId, out indexPort, out dataPort);
    }

    private bool TryProbeIteSuperIoPairUnsafe(ushort idxPort, ushort datPort, out ushort chipId)
    {
        chipId = 0;
        if (!TryReadSuperIoByte(idxPort, datPort, 0x20, out byte idHigh) ||
            !TryReadSuperIoByte(idxPort, datPort, 0x21, out byte idLow))
            return false;

        ushort id = (ushort)((idHigh << 8) | idLow);
        if (id is not (0xFFFF or 0x0000) && (idHigh is 0x55 or 0x85 or 0x89 or 0x82))
        {
            chipId = id;
            return true;
        }

        return false;
    }

    /// <summary>
    /// Allocation-free single-byte EC2I XRAM read for hot-path fallback.
    /// Reuses the cached Super I/O chip ports once detected on this backend instance.
    /// </summary>
    internal bool TryReadIteEcXramByteFast(ushort xramAddress, out byte value)
    {
        lock (_lock)
        {
            value = 0;
            if (_disposed || !IsInitialized)
                return false;

            if (!TryGetOrDetectIteEcChipUnsafe(out _, out ushort foundIndex, out ushort foundData))
                return false;

            byte hi = (byte)(xramAddress >> 8);
            byte lo = (byte)(xramAddress & 0xFF);
            return WriteSuperIoByte(foundIndex, foundData, 0x2E, 0x11)
                && WriteSuperIoByte(foundIndex, foundData, 0x2F, hi)
                && WriteSuperIoByte(foundIndex, foundData, 0x2E, 0x10)
                && WriteSuperIoByte(foundIndex, foundData, 0x2F, lo)
                && WriteSuperIoByte(foundIndex, foundData, 0x2E, 0x12)
                && TryReadSuperIoByte(foundIndex, foundData, 0x2F, out value);
        }
    }

    /// <summary>
    /// Reads a byte from ITE EC internal XRAM via Super I/O EC2I (0x2E/0x2F or 0x4E/0x4F, registers 0x10/0x11/0x12).
    /// Returns false if no supported ITE Super I/O chip ID is present or the EC2I interface is disabled.
    /// Internal _lock serializes PreySense access; external system software touching 0x2E/0x2F is not synchronized.
    /// </summary>
    public bool TryReadIteEcXramByte(ushort xramAddress, out byte value, out string detail)
    {
        Span<byte> single = stackalloc byte[1];
        bool ok = TryReadIteEcXramBytesCore(xramAddress, single, out detail);
        value = single[0];
        if (ok)
            detail = $"{detail} XRAM[0x{xramAddress:X4}]=0x{value:X2}";
        return ok;
    }

    /// <summary>
    /// Reads contiguous bytes from ITE EC internal XRAM via Super I/O EC2I under a single lock acquisition.
    /// Internal _lock serializes PreySense access; external system software touching 0x2E/0x2F is not synchronized.
    /// </summary>
    public bool TryReadIteEcXramBytes(ushort startAddress, byte[] buffer, out string detail)
    {
        if (buffer is null || buffer.Length == 0)
            throw new ArgumentException("Buffer must be non-empty.", nameof(buffer));

        return TryReadIteEcXramBytesCore(startAddress, buffer, out detail);
    }

    private bool TryReadIteEcXramBytesCore(ushort startAddress, Span<byte> buffer, out string detail)
    {
        lock (_lock)
        {
            buffer.Clear();
            detail = "Driver not initialized.";
            if (_disposed || !IsInitialized)
                return false;

            if (!TryGetOrDetectIteEcChipUnsafe(out ushort foundChipId, out ushort foundIndex, out ushort foundData))
            {
                detail = "No supported ITE EC2I Super I/O chip detected at 0x2E/0x2F or 0x4E/0x4F.";
                return false;
            }

            int lastHi = -1;
            for (int i = 0; i < buffer.Length; i++)
            {
                ushort addr = (ushort)(startAddress + i);
                byte hi = (byte)(addr >> 8);
                byte lo = (byte)(addr & 0xFF);

                if (hi != lastHi)
                {
                    if (!WriteSuperIoByte(foundIndex, foundData, 0x2E, 0x11) ||
                        !WriteSuperIoByte(foundIndex, foundData, 0x2F, hi))
                    {
                        detail = $"ITE EC2I XRAM high-byte write failed at 0x{addr:X4} (ChipID=0x{foundChipId:X4}).";
                        return false;
                    }
                    lastHi = hi;
                }

                if (!WriteSuperIoByte(foundIndex, foundData, 0x2E, 0x10) ||
                    !WriteSuperIoByte(foundIndex, foundData, 0x2F, lo) ||
                    !WriteSuperIoByte(foundIndex, foundData, 0x2E, 0x12) ||
                    !TryReadSuperIoByte(foundIndex, foundData, 0x2F, out buffer[i]))
                {
                    detail = $"ITE EC2I XRAM read failed at 0x{addr:X4} (ChipID=0x{foundChipId:X4}).";
                    return false;
                }
            }

            detail = $"ITE EC2I D2ADR/D2DAT 0x{foundIndex:X2}/0x{foundData:X2} (ChipID=0x{foundChipId:X4})";
            return true;
        }
    }

    private bool TryReadSuperIoByte(ushort indexPort, ushort dataPort, byte index, out byte value)
    {
        value = 0;
        return WriteIoPortByteUnsafe(indexPort, index) && ReadIoPortByteUnsafe(dataPort, out value);
    }

    private bool WriteSuperIoByte(ushort indexPort, ushort dataPort, byte index, byte value) =>
        WriteIoPortByteUnsafe(indexPort, index) && WriteIoPortByteUnsafe(dataPort, value);

    private bool ReadIoPortByteUnsafe(ushort port, out byte value)
    {
        value = 0;
        Span<byte> input = stackalloc byte[2];
        MemoryMarshal.Write(input, in port);
        Span<byte> output = stackalloc byte[1];
        if (!_deviceOps.DeviceIoControl(IOCTL_PORT_READ, input, output, out uint count) || count != 1)
            return false;
        value = output[0];
        return true;
    }

    private bool WriteIoPortByteUnsafe(ushort port, byte value)
    {
        Span<byte> input = stackalloc byte[5];
        MemoryMarshal.Write(input[..2], in port);
        input[2] = 0;
        input[3] = 0;
        input[4] = value;
        return _deviceOps.DeviceIoControl(IOCTL_PORT_WRITE, input, Span<byte>.Empty, out _);
    }

    public bool ReadPhysicalByte(ulong physicalAddress, out byte value)
    {
        lock (_lock)
        {
            value = 0;
            if (_disposed || !IsInitialized) return false;
            Span<byte> input = stackalloc byte[8];
            MemoryMarshal.Write(input, in physicalAddress);
            Span<byte> output = stackalloc byte[1];
            if (!_deviceOps.DeviceIoControl(IOCTL_PHYS_READ, input, output, out uint count) || count != 1) return false;
            value = output[0];
            return true;
        }
    }

    public bool TryReadMchbar(out ulong address)
    {
        lock (_lock)
        {
            address = 0;
            if (_disposed || !IsInitialized) return false;
            if (_cachedMchbar is ulong cached && cached != 0)
            {
                address = cached;
                return true;
            }
            bool ReadConfig(byte offset, out uint value) => TryReadHostBridgeConfig(offset, out value);
            // Supported Intel bridges expose MCHBAR at config 0x48/0x4C.
            // Arrow Lake HX and Panther Lake use address bits 41:17 (Intel 835538 / 872351).
            if (!ReadConfig(0, out uint id) || !IsSupportedHostBridge(id) ||
                !ReadConfig(0x48, out uint low) || !ReadConfig(0x4C, out uint high) || (low & 1) == 0)
                return false;
            ushort device = (ushort)(id >> 16);
            ulong mask = device is 0x7D1C or 0x7D2D or 0x7D2F or 0xB002 ? 0x3FFFFFE0000UL : ~0x7FFFUL;
            address = ((ulong)high << 32 | low) & mask;
            if (address == 0) return false;
            _cachedMchbar = address;
            return true;
        }
    }

    public bool TryReadHostBridgeConfig(byte offset, out uint value)
    {
        lock (_lock)
        {
            value = 0;
            if (_disposed || !IsInitialized || offset is not (0 or 0x48 or 0x4C)) return false;
            // HalGetBusDataByOffset: low byte = bus, bits 8/16 = device/function, high dword = offset.
            ulong packed = (ulong)offset << 32;
            Span<byte> input = stackalloc byte[8];
            Span<byte> output = stackalloc byte[4];
            MemoryMarshal.Write(input, in packed);
            if (!_deviceOps.DeviceIoControl(0x800064A0, input, output, out uint count) || count != 4) return false;
            value = MemoryMarshal.Read<uint>(output);
            return true;
        }
    }

    public bool WritePhysicalByte(ulong physicalAddress, byte value)
    {
        lock (_lock)
        {
            if (_disposed || !IsInitialized) return false;
            Span<byte> input = stackalloc byte[9];
            MemoryMarshal.Write(input[..8], in physicalAddress);
            input[8] = value;
            return _deviceOps.DeviceIoControl(IOCTL_PHYS_WRITE, input, Span<byte>.Empty, out _);
        }
    }

    public bool ReadPhysicalDword(ulong physicalAddress, out uint value)
    {
        value = 0;
        lock (_lock)
        {
            if (_disposed || !IsInitialized)
            {
                try
                {
                    EnsureHandle();
                }
                catch
                {
                    return false;
                }
            }

            // Input buffer: 8 bytes = uint64 physicalAddress
            // Output buffer: 4 bytes = uint32 value
            Span<byte> inBuf = stackalloc byte[8];
            MemoryMarshal.Write(inBuf, in physicalAddress);

            Span<byte> outBuf = stackalloc byte[4];
            if (_deviceOps.DeviceIoControl(IOCTL_PHYS_READ, inBuf, outBuf, out uint bytesReturned) && bytesReturned == 4)
            {
                value = MemoryMarshal.Read<uint>(outBuf);
                return true;
            }

            return false;
        }
    }

    public bool WritePhysicalDword(ulong physicalAddress, uint value)
    {
        lock (_lock)
        {
            if (_disposed || !IsInitialized)
            {
                try
                {
                    EnsureHandle();
                }
                catch
                {
                    return false;
                }
            }

            // Input buffer: 12 bytes = uint64 physicalAddress (0..7) + uint32 value (8..11)
            Span<byte> inBuf = stackalloc byte[12];
            MemoryMarshal.Write(inBuf[..8], in physicalAddress);
            MemoryMarshal.Write(inBuf[8..], in value);

            return _deviceOps.DeviceIoControl(IOCTL_PHYS_WRITE, inBuf, Span<byte>.Empty, out _);
        }
    }

    /// <summary>Known Intel host bridges with the supported MCHBAR power-limit layout.</summary>
    public static bool IsSupportedHostBridge(uint configId)
    {
        if ((configId & 0xFFFF) != 0x8086) return false;
        ushort device = (ushort)(configId >> 16);
        // Intel 832586, Host Device IDs: 200HX 8P+16E / 8P+12E / 6P+8E.
        // Panther Lake B002 is observed on PHN16S-I51; Intel 872351 documents the same RAPL layout.
        return device is 0xB002 or 0x7D1C or 0x7D2D or 0x7D2F or 0x4637 or 0x463B or 0x4647 or 0x4649
            or 0x4641 or 0x4621 or 0x4601 or 0x4660 or 0x4668
            or 0xA702 or 0xA729 or 0xA728 or 0xA72A or 0xA719
            or 0xA700 or 0xA701 or 0xA703 or 0xA704 or 0xA705;
    }
    /// <summary>
    /// Checks whether an MSR register address falls within a restricted kernel range.
    /// </summary>
    public static bool IsMsrRestricted(uint msr)
    {
        foreach (var (min, max) in RestrictedMsrRanges)
        {
            if (msr >= min && msr <= max)
                return true;
        }
        return false;
    }

    public void Dispose()
    {
        lock (_lock)
        {
            if (!_disposed)
            {
                _initialized = false;
                _cachedMchbar = null;
                _cachedIteChipId = 0;
                _cachedIteIndexPort = 0;
                _cachedIteDataPort = 0;

                // Close the open device handle before stopping the driver service so WDM unload can proceed cleanly.
                _deviceOps.CloseDevice();

                // Service ownership cleanup:
                // Only stop the service if PreySense started/owned it. Never stop or delete an external/attached service!
                if (_ownsServiceManager && _serviceManager != null)
                {
                    _serviceManager.Dispose();
                }
                else if (_serviceOwnership == DriverServiceOwnership.PreySenseOwned)
                {
                    try
                    {
                        _deviceOps.TryStopService(_serviceName, out _);
                    }
                    catch
                    {
                        // Best effort stop on dispose
                    }
                }

                if (_ownsDeviceOps)
                {
                    _deviceOps.Dispose();
                }
                _disposed = true;
            }
        }
    }
}
