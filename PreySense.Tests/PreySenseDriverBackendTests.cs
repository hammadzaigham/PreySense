using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Hardware;

namespace PreySense.Tests;

[TestClass]
public class PreySenseDriverBackendTests
{
    private sealed class MockDriverExtractor : IPreySenseDriverExtractor
    {
        public string DriverFilePath { get; } = Path.Combine(Path.GetTempPath(), "PreySenseDriver.sys");

        public bool EnsureDriverExtracted(out string? extractedPath, out string? errorMessage)
        {
            extractedPath = DriverFilePath;
            errorMessage = null;
            return true;
        }
    }

    private sealed class MockDriverDeviceOps : IPreySenseDriverDeviceOperations
    {
        public bool IsOpen { get; set; }
        public string? OpenedPath { get; private set; }
        public int CloseDeviceCallCount { get; private set; }
        public int DisposeCallCount { get; private set; }

        public bool ServiceIsRunning { get; set; } = true;
        public string? ServiceStatusDetail { get; set; } = "Service is RUNNING";

        public bool ServiceStartShouldSucceed { get; set; } = true;
        public string? ServiceStartErrorDetail { get; set; }
        public int StartServiceCallCount { get; private set; }

        public string? ServiceBinaryPath { get; set; }

        public Exception? OpenDeviceException { get; set; }

        public Dictionary<uint, ulong> MsrRegisters { get; } = new();
        public Dictionary<ulong, uint> PhysicalDwords { get; } = new();
        public Dictionary<ulong, uint> PciRegisters { get; } = new();

        public List<(uint Code, byte[] InData)> RecordedIoctls { get; } = new();
        public bool FailIoctls { get; set; }

        public void OpenDevice(string devicePath)
        {
            if (OpenDeviceException != null)
                throw OpenDeviceException;

            OpenedPath = devicePath;
            IsOpen = true;
        }

        public void CloseDevice()
        {
            CloseDeviceCallCount++;
            IsOpen = false;
        }

        public bool DeviceIoControl(uint ioctlCode, ReadOnlySpan<byte> inBuffer, Span<byte> outBuffer, out uint bytesReturned)
        {
            bytesReturned = 0;
            if (!IsOpen || FailIoctls)
                return false;

            byte[] copy = inBuffer.ToArray();
            RecordedIoctls.Add((ioctlCode, copy));

            switch (ioctlCode)
            {
                case 0x800064A0:
                    if (inBuffer.Length == 8 && outBuffer.Length == 4 &&
                        PciRegisters.TryGetValue(MemoryMarshal.Read<ulong>(inBuffer), out uint pci))
                    {
                        MemoryMarshal.Write(outBuffer, in pci);
                        bytesReturned = 4;
                        return true;
                    }
                    return false;
                case PreySenseDriverBackend.IOCTL_MSR_READ:
                    if (inBuffer.Length == 4 && outBuffer.Length >= 8)
                    {
                        uint msr = MemoryMarshal.Read<uint>(inBuffer);
                        if (MsrRegisters.TryGetValue(msr, out ulong val))
                        {
                            MemoryMarshal.Write(outBuffer, in val);
                            bytesReturned = 8;
                            return true;
                        }
                    }
                    return false;

                case PreySenseDriverBackend.IOCTL_MSR_WRITE:
                    if (inBuffer.Length == 12)
                    {
                        uint msr = MemoryMarshal.Read<uint>(inBuffer[..4]);
                        ulong val = MemoryMarshal.Read<ulong>(inBuffer[4..]);
                        MsrRegisters[msr] = val;
                        bytesReturned = 0;
                        return true;
                    }
                    return false;

                case PreySenseDriverBackend.IOCTL_PHYS_READ:
                    if (inBuffer.Length == 8 && outBuffer.Length >= 4)
                    {
                        ulong addr = MemoryMarshal.Read<ulong>(inBuffer);
                        if (PhysicalDwords.TryGetValue(addr, out uint dw))
                        {
                            MemoryMarshal.Write(outBuffer, in dw);
                            bytesReturned = 4;
                            return true;
                        }
                    }
                    return false;

                case PreySenseDriverBackend.IOCTL_PHYS_WRITE:
                    if (inBuffer.Length == 12)
                    {
                        ulong addr = MemoryMarshal.Read<ulong>(inBuffer[..8]);
                        uint dw = MemoryMarshal.Read<uint>(inBuffer[8..]);
                        PhysicalDwords[addr] = dw;
                        bytesReturned = 0;
                        return true;
                    }
                    return false;
            }

            return false;
        }

        public bool ServiceExistsResult { get; set; } = true;
        public int ServiceExistsCallCount { get; private set; }
        public bool ServiceExists(string serviceName)
        {
            ServiceExistsCallCount++;
            return ServiceExistsResult;
        }

        public bool CreateServiceShouldSucceed { get; set; } = true;
        public string? CreateServiceErrorDetail { get; set; }
        public int CreateServiceCallCount { get; private set; }
        public string? CreatedBinaryPath { get; private set; }
        public bool TryCreateService(string serviceName, string displayName, string binaryPath, out string? errorDetail)
        {
            CreateServiceCallCount++;
            CreatedBinaryPath = binaryPath;
            errorDetail = CreateServiceErrorDetail;
            if (CreateServiceShouldSucceed)
            {
                ServiceExistsResult = true;
                ServiceBinaryPath = binaryPath;
                return true;
            }
            return false;
        }

        public bool DeleteServiceShouldSucceed { get; set; } = true;
        public string? DeleteServiceErrorDetail { get; set; }
        public int DeleteServiceCallCount { get; private set; }
        public bool TryDeleteService(string serviceName, out string? errorDetail)
        {
            DeleteServiceCallCount++;
            errorDetail = DeleteServiceErrorDetail;
            if (DeleteServiceShouldSucceed)
            {
                ServiceExistsResult = false;
                return true;
            }
            return false;
        }

        public bool IsServiceRunning(string serviceName, out string? statusDetail)
        {
            statusDetail = ServiceStatusDetail;
            return ServiceIsRunning;
        }

        public bool TryStartService(string serviceName, out string? errorDetail)
        {
            StartServiceCallCount++;
            errorDetail = ServiceStartErrorDetail;
            if (ServiceStartShouldSucceed)
            {
                ServiceIsRunning = true;
                OpenDeviceException = null; // Clear failure once service has started
                return true;
            }
            return false;
        }

        public int StopServiceCallCount { get; private set; }

        public bool TryStopService(string serviceName, out string? errorDetail)
        {
            StopServiceCallCount++;
            errorDetail = null;
            ServiceIsRunning = false;
            return true;
        }

        public string? QueryServiceBinaryPath(string serviceName) => ServiceBinaryPath;

        public bool TryChangeServiceBinaryPath(string serviceName, string binaryPath, out string? errorDetail)
        {
            errorDetail = null;
            ServiceBinaryPath = binaryPath;
            return true;
        }

        public void Dispose()
        {
            DisposeCallCount++;
            CloseDevice();
        }
    }

    [TestMethod]
    public void MchbarDiscovery_PlacesConfigOffsetInHighDword()
    {
        var ops = new MockDriverDeviceOps();
        ops.PciRegisters[0] = 0x7D1C8086;
        ops.PciRegisters[0x48UL << 32] = 0xFEDC0001;
        ops.PciRegisters[0x4CUL << 32] = 0;
        using var backend = new PreySenseDriverBackend("PreySenseDriver", ops);
        Assert.IsTrue(backend.Initialize(out var error), error);
        Assert.IsTrue(backend.TryReadMchbar(out ulong address));
        Assert.AreEqual(0xFEDC0000UL, address);
        Assert.HasCount(3, ops.RecordedIoctls);
        Assert.AreEqual(0x48UL << 32, BitConverter.ToUInt64(ops.RecordedIoctls[1].InData));
        Assert.AreEqual(0x4CUL << 32, BitConverter.ToUInt64(ops.RecordedIoctls[2].InData));
    }

    [TestMethod]
    [DataRow(0x463B8086u)]
    [DataRow(0x46378086u)]
    [DataRow(0x7D1C8086u)]
    public void MchbarDiscovery_AcceptsKnownRaptorLakeHostBridges(uint hostBridgeId)
    {
        var ops = new MockDriverDeviceOps();
        ops.PciRegisters[0] = hostBridgeId;
        ops.PciRegisters[0x48UL << 32] = 0xFEDC0001;
        ops.PciRegisters[0x4CUL << 32] = 0;
        using var backend = new PreySenseDriverBackend("PreySenseDriver", ops);
        Assert.IsTrue(backend.Initialize(out var error), error);
        Assert.IsTrue(backend.TryReadMchbar(out ulong address));
        Assert.AreEqual(0xFEDC0000UL, address);
    }

    [TestMethod]
    public void MchbarDiscovery_RejectsUnknownHostBridge()
    {
        var ops = new MockDriverDeviceOps();
        ops.PciRegisters[0] = 0x12348086;
        ops.PciRegisters[0x48UL << 32] = 0xFEDC0001;
        ops.PciRegisters[0x4CUL << 32] = 0;
        using var backend = new PreySenseDriverBackend("PreySenseDriver", ops);
        Assert.IsTrue(backend.Initialize(out var error), error);
        Assert.IsFalse(backend.TryReadMchbar(out _));
    }

    [TestMethod]
    [DataRow(0x7D1C8086u)]
    [DataRow(0x7D2D8086u)]
    [DataRow(0x7D2F8086u)]
    public void MchbarDiscovery_ArrowLakeHxUsesDocumentedAddressBits(uint id)
    {
        var ops = new MockDriverDeviceOps();
        ops.PciRegisters[0] = id;
        // Keep the enabled bit, discard reserved low bits and reserved high bits;
        // retain valid address bits above 4 GiB instead of hardcoding FEDxxxxx.
        ops.PciRegisters[0x48UL << 32] = 0xFEDC8001;
        ops.PciRegisters[0x4CUL << 32] = 0x80000002;
        using var backend = new PreySenseDriverBackend("PreySenseDriver", ops);
        Assert.IsTrue(backend.Initialize(out var error), error);
        Assert.IsTrue(backend.TryReadMchbar(out ulong address));
        Assert.AreEqual(0x2FEDC0000UL, address);
        Assert.IsFalse(ops.RecordedIoctls.Any(call => call.Code == PreySenseDriverBackend.IOCTL_PHYS_WRITE));
    }

    [TestMethod]
    [DataRow(0xB0028086u, 0xFEDC8001u, 0x80000002u, true, 0x2FEDC0000UL)]
    [DataRow(0xB0028086u, 0xFEDC8000u, 0x00000002u, false, 0UL)]
    [DataRow(0xB0028086u, 0x00008001u, 0x80000000u, false, 0UL)]
    [DataRow(0xB0021234u, 0xFEDC0001u, 0u, false, 0UL)]
    [DataRow(0xB0FF8086u, 0xFEDC0001u, 0u, false, 0UL)]
    public void MchbarDiscovery_PantherLakeB002UsesDocumentedAddressBits(
        uint id, uint low, uint high, bool expected, ulong expectedAddress)
    {
        var ops = new MockDriverDeviceOps();
        ops.PciRegisters[0] = id;
        ops.PciRegisters[0x48UL << 32] = low;
        ops.PciRegisters[0x4CUL << 32] = high;
        using var backend = new PreySenseDriverBackend("PreySenseDriver", ops);
        Assert.IsTrue(backend.Initialize(out var error), error);
        Assert.AreEqual(expected, backend.TryReadMchbar(out ulong address));
        Assert.AreEqual(expectedAddress, address);
        Assert.IsFalse(ops.RecordedIoctls.Any(call => call.Code == PreySenseDriverBackend.IOCTL_PHYS_WRITE));
    }

    [TestMethod]
    public void MchbarCatalog_UsesThreeDocumentedLayoutsAndRejectsUnknownIntelIds()
    {
        Assert.AreEqual(86, IntelMchbarLayouts.CatalogCount);
        Assert.IsTrue(IntelMchbarLayouts.TryGetLayout(0x9B54, out var comet));
        Assert.AreEqual(IntelMchbarAddressLayout.Bits39To15, comet);
        Assert.AreEqual(IntelMchbarLayouts.MaskBits39To15, IntelMchbarLayouts.GetAddressMask(comet));
        Assert.IsTrue(IntelMchbarLayouts.TryGetLayout(0x9A14, out var tiger));
        Assert.AreEqual(IntelMchbarAddressLayout.Bits39To17, tiger);
        Assert.IsTrue(IntelMchbarLayouts.TryGetLayout(0x4601, out var alder));
        Assert.AreEqual(IntelMchbarAddressLayout.Bits42To17, alder);
        Assert.IsTrue(IntelMchbarLayouts.TryGetLayout(0xB002, out var panther));
        Assert.AreEqual(IntelMchbarAddressLayout.Bits42To17, panther);
        Assert.IsFalse(IntelMchbarLayouts.TryGetLayout(0xB0FF, out _));
        Assert.IsFalse(PreySenseDriverBackend.IsSupportedHostBridge(0x12348086u));
        Assert.IsTrue(PreySenseDriverBackend.IsSupportedHostBridge(0xA7028086u));
    }

    [TestMethod]
    public void MchbarDiscovery_TigerLakeUsesBits39To17Mask()
    {
        var ops = new MockDriverDeviceOps();
        ops.PciRegisters[0] = 0x9A148086u;
        // Keep enable bit; clear reserved bits below bit 17 under the Tiger Lake mask.
        ops.PciRegisters[0x48UL << 32] = 0xFEDC8001u;
        ops.PciRegisters[0x4CUL << 32] = 0u;
        using var backend = new PreySenseDriverBackend("PreySenseDriver", ops);
        Assert.IsTrue(backend.Initialize(out var error), error);
        Assert.IsTrue(backend.TryReadMchbar(out ulong address));
        Assert.AreEqual(0xFEDC0000UL, address);
    }

    [TestMethod]
    public void MchbarDiscovery_AlderLakeClearsReservedBitsBelowBit17()
    {
        var ops = new MockDriverDeviceOps();
        ops.PciRegisters[0] = 0x46018086u;
        // Old ~0x7FFF fallback would retain bit 16; Bits42To17 must clear it.
        ops.PciRegisters[0x48UL << 32] = 0xFEDD0001u;
        ops.PciRegisters[0x4CUL << 32] = 0u;
        using var backend = new PreySenseDriverBackend("PreySenseDriver", ops);
        Assert.IsTrue(backend.Initialize(out var error), error);
        Assert.IsTrue(backend.TryReadMchbar(out ulong address));
        Assert.AreEqual(0xFEDC0000UL, address);
        Assert.AreNotEqual(0xFEDD0000UL, address);
    }

    [TestMethod]
    public void Constructor_NormalizesDeviceAndServiceNames()
    {
        using var backend1 = new PreySenseDriverBackend("PreySenseDriver", new MockDriverDeviceOps());
        Assert.AreEqual("PreySenseDriver", backend1.ServiceName);
        Assert.AreEqual(@"\\.\PreySenseDriver", backend1.DevicePath);

        using var backend2 = new PreySenseDriverBackend(@"\\.\CustomDriver", new MockDriverDeviceOps());
        Assert.AreEqual("CustomDriver", backend2.ServiceName);
        Assert.AreEqual(@"\\.\CustomDriver", backend2.DevicePath);
    }

    [TestMethod]
    public void Constructor_EmptyServiceName_ThrowsArgumentException()
    {
        bool caught = false;
        try
        {
            _ = new PreySenseDriverBackend("   ");
        }
        catch (ArgumentException)
        {
            caught = true;
        }
        Assert.IsTrue(caught, "Expected ArgumentException for empty service name.");
    }

    [TestMethod]
    public void Initialize_WhenServiceRunningAndDeviceAccessible_Succeeds()
    {
        var mockOps = new MockDriverDeviceOps { ServiceIsRunning = true };
        using var backend = new PreySenseDriverBackend("PreySenseDriver", mockOps);

        bool ok = backend.Initialize(out string? err);
        Assert.IsTrue(ok);
        Assert.IsNull(err);
        Assert.IsTrue(backend.IsInitialized);
        Assert.AreEqual(@"\\.\PreySenseDriver", mockOps.OpenedPath);
    }

    [TestMethod]
    public void Initialize_ServiceNotRunning_AttemptStartDisabled_ReturnsExplicitError()
    {
        var mockOps = new MockDriverDeviceOps
        {
            ServiceIsRunning = false,
            ServiceStatusDetail = "Service state is 1 (STOPPED)",
            OpenDeviceException = new FileNotFoundException("Device not found")
        };
        using var backend = new PreySenseDriverBackend("PreySenseDriver", mockOps);

        bool ok = backend.Initialize(out string? err, attemptStartService: false);
        Assert.IsFalse(ok);
        Assert.IsNotNull(err);
        StringAssert.Contains(err, "Driver service 'PreySenseDriver' is not running");
        StringAssert.Contains(err, "Service state is 1 (STOPPED)");
        Assert.IsFalse(backend.IsInitialized);
    }

    [TestMethod]
    public void Initialize_ServiceNotRunning_AttemptStartEnabled_StartsServiceAndOpens()
    {
        var mockOps = new MockDriverDeviceOps
        {
            ServiceIsRunning = false,
            ServiceStatusDetail = "Service state is 1 (STOPPED)",
            OpenDeviceException = new FileNotFoundException("Device not found"),
            ServiceStartShouldSucceed = true
        };

        using var service = new PreySenseDriverService("PreySenseDriver", mockOps, new MockDriverExtractor());
        using var backend = new PreySenseDriverBackend("PreySenseDriver", mockOps, service);

        bool ok = backend.Initialize(out string? err, attemptStartService: true);
        Assert.IsTrue(ok, err);
        Assert.IsNull(err);
        Assert.IsTrue(backend.IsInitialized);
        Assert.AreEqual(1, mockOps.StartServiceCallCount);
    }

    [TestMethod]
    public void Initialize_AccessDeniedOpeningDevice_ReturnsExplicitAdminGuidance()
    {
        var mockOps = new MockDriverDeviceOps
        {
            ServiceIsRunning = true,
            OpenDeviceException = new UnauthorizedAccessException("Access denied opening device '\\\\.\\PreySenseDriver'. Win32 Error 5 (ERROR_ACCESS_DENIED). Run as Administrator.")
        };
        using var backend = new PreySenseDriverBackend("PreySenseDriver", mockOps);

        bool ok = backend.Initialize(out string? err);
        Assert.IsFalse(ok);
        Assert.IsNotNull(err);
        StringAssert.Contains(err, "Access denied");
        StringAssert.Contains(err, "Administrator");
    }

    [TestMethod]
    public void ReadMsr_EncodesIoctlAndPayloadCorrectly()
    {
        var mockOps = new MockDriverDeviceOps();
        mockOps.MsrRegisters[0x610] = 0x0042846000DF82A8UL;

        using var backend = new PreySenseDriverBackend("PreySenseDriver", mockOps);
        bool ok = backend.ReadMsr(0x610, out ulong value);

        Assert.IsTrue(ok);
        Assert.AreEqual(0x0042846000DF82A8UL, value);
        Assert.HasCount(1, mockOps.RecordedIoctls);
        Assert.AreEqual(PreySenseDriverBackend.IOCTL_MSR_READ, mockOps.RecordedIoctls[0].Code);
        Assert.HasCount(4, mockOps.RecordedIoctls[0].InData);
        Assert.AreEqual(0x610u, BitConverter.ToUInt32(mockOps.RecordedIoctls[0].InData, 0));
    }

    [TestMethod]
    public void WriteMsr_EncodesIoctlAnd12BytePayloadCorrectly()
    {
        var mockOps = new MockDriverDeviceOps();

        using var backend = new PreySenseDriverBackend("PreySenseDriver", mockOps);
        bool ok = backend.WriteMsr(0x610, 0x0042846000DF82A8UL);

        Assert.IsTrue(ok);
        Assert.HasCount(1, mockOps.RecordedIoctls);
        Assert.AreEqual(PreySenseDriverBackend.IOCTL_MSR_WRITE, mockOps.RecordedIoctls[0].Code);
        Assert.HasCount(12, mockOps.RecordedIoctls[0].InData);

        uint writtenMsr = BitConverter.ToUInt32(mockOps.RecordedIoctls[0].InData, 0);
        ulong writtenVal = BitConverter.ToUInt64(mockOps.RecordedIoctls[0].InData, 4);

        Assert.AreEqual(0x610u, writtenMsr);
        Assert.AreEqual(0x0042846000DF82A8UL, writtenVal);
        Assert.AreEqual(0x0042846000DF82A8UL, mockOps.MsrRegisters[0x610]);
    }

    [TestMethod]
    public void WriteMsr_RestrictedKernelMsrs_BlockedBySafetyGuardrail()
    {
        var mockOps = new MockDriverDeviceOps();
        using var backend = new PreySenseDriverBackend("PreySenseDriver", mockOps);

        // Sysenter MSRs (0x174 - 0x176)
        Assert.IsTrue(PreySenseDriverBackend.IsMsrRestricted(0x174));
        Assert.IsTrue(PreySenseDriverBackend.IsMsrRestricted(0x175));
        Assert.IsTrue(PreySenseDriverBackend.IsMsrRestricted(0x176));
        Assert.IsFalse(backend.WriteMsr(0x174, 0x1234));
        Assert.IsFalse(backend.WriteMsr(0x175, 0x1234));
        Assert.IsFalse(backend.WriteMsr(0x176, 0x1234));

        // Syscall / LSTAR MSRs (0xC0000080 - 0xC0000084)
        Assert.IsTrue(PreySenseDriverBackend.IsMsrRestricted(0xC0000080));
        Assert.IsTrue(PreySenseDriverBackend.IsMsrRestricted(0xC0000081));
        Assert.IsTrue(PreySenseDriverBackend.IsMsrRestricted(0xC0000082)); // LSTAR
        Assert.IsTrue(PreySenseDriverBackend.IsMsrRestricted(0xC0000083));
        Assert.IsTrue(PreySenseDriverBackend.IsMsrRestricted(0xC0000084));
        Assert.IsFalse(backend.WriteMsr(0xC0000082, 0xDEADBEEFCAFEUL));

        // Ensure zero IOCTLs were dispatched for restricted writes
        Assert.IsEmpty(mockOps.RecordedIoctls);
    }

    [TestMethod]
    public void ReadPhysicalDword_EncodesIoctlAndAddressCorrectly()
    {
        var mockOps = new MockDriverDeviceOps();
        mockOps.PhysicalDwords[0xFE8004BC] = 0xFF2D280FU;

        using var backend = new PreySenseDriverBackend("PreySenseDriver", mockOps);
        bool ok = backend.ReadPhysicalDword(0xFE8004BC, out uint value);

        Assert.IsTrue(ok);
        Assert.AreEqual(0xFF2D280FU, value);
        Assert.HasCount(1, mockOps.RecordedIoctls);
        Assert.AreEqual(PreySenseDriverBackend.IOCTL_PHYS_READ, mockOps.RecordedIoctls[0].Code);
        Assert.HasCount(8, mockOps.RecordedIoctls[0].InData);
        Assert.AreEqual(0xFE8004BCUL, BitConverter.ToUInt64(mockOps.RecordedIoctls[0].InData, 0));
    }

    [TestMethod]
    public void WritePhysicalDword_EncodesIoctlAnd12BytePayloadCorrectly()
    {
        var mockOps = new MockDriverDeviceOps();

        using var backend = new PreySenseDriverBackend("PreySenseDriver", mockOps);
        bool ok = backend.WritePhysicalDword(0xFE8004BC, 0xFF2D280FU);

        Assert.IsTrue(ok);
        Assert.HasCount(1, mockOps.RecordedIoctls);
        Assert.AreEqual(PreySenseDriverBackend.IOCTL_PHYS_WRITE, mockOps.RecordedIoctls[0].Code);
        Assert.HasCount(12, mockOps.RecordedIoctls[0].InData);

        ulong writtenAddr = BitConverter.ToUInt64(mockOps.RecordedIoctls[0].InData, 0);
        uint writtenVal = BitConverter.ToUInt32(mockOps.RecordedIoctls[0].InData, 8);

        Assert.AreEqual(0xFE8004BCUL, writtenAddr);
        Assert.AreEqual(0xFF2D280FU, writtenVal);
        Assert.AreEqual(0xFF2D280FU, mockOps.PhysicalDwords[0xFE8004BC]);
    }

    [TestMethod]
    public void IDisposable_ClosesHandleAndPreventsSubsequentCalls()
    {
        var mockOps = new MockDriverDeviceOps();
        var backend = new PreySenseDriverBackend("PreySenseDriver", mockOps);

        Assert.IsTrue(backend.Initialize(out _));
        Assert.IsTrue(backend.IsInitialized);

        backend.Dispose();
        Assert.IsFalse(backend.IsInitialized);
        Assert.AreEqual(1, mockOps.CloseDeviceCallCount);

        // Post-dispose should return false gracefully or throw ObjectDisposedException on EnsureHandle
        Assert.IsFalse(backend.ReadMsr(0x610, out _));
        Assert.IsFalse(backend.WriteMsr(0x610, 100));
        Assert.IsFalse(backend.ReadPhysicalDword(0xFE8004BC, out _));
        Assert.IsFalse(backend.WritePhysicalDword(0xFE8004BC, 100));
    }

    [TestMethod]
    public void ServiceOwnership_AttachedService_IsNotStoppedOnDispose()
    {
        var mockOps = new MockDriverDeviceOps
        {
            ServiceIsRunning = true
        };

        using (var backend = new PreySenseDriverBackend("PreySenseDriver", mockOps))
        {
            Assert.IsTrue(backend.Initialize(out string? err));
            Assert.AreEqual(DriverServiceOwnership.ExternalAttached, backend.ServiceOwnership);
        }

        // On Dispose, because the service was already running (attached), TryStopService must NOT be called
        Assert.AreEqual(0, mockOps.StopServiceCallCount, "External service must not be stopped on Dispose");
        Assert.AreEqual(1, mockOps.CloseDeviceCallCount);
    }

    [TestMethod]
    public void ServiceOwnership_PreySenseOwnedService_IsStoppedOnDispose()
    {
        var mockOps = new MockDriverDeviceOps
        {
            ServiceIsRunning = false,
            ServiceStatusDetail = "Service state is 1 (STOPPED)",
            ServiceStartShouldSucceed = true
        };

        using var service = new PreySenseDriverService("PreySenseDriver", mockOps, new MockDriverExtractor());
        using (var backend = new PreySenseDriverBackend("PreySenseDriver", mockOps, service))
        {
            bool init = backend.Initialize(out string? err, attemptStartService: true);
            Assert.IsTrue(init, $"Initialize failed with error: {err}");
            Assert.AreEqual(DriverServiceOwnership.PreySenseOwned, backend.ServiceOwnership);
            Assert.AreEqual(1, mockOps.StartServiceCallCount);
        }

        // On Dispose, because PreySense started the service, TryStopService MUST be called
        Assert.AreEqual(1, mockOps.StopServiceCallCount, "PreySense-started service must be stopped on Dispose");
        Assert.AreEqual(1, mockOps.CloseDeviceCallCount);
    }

    #region Hardware Tests (Opt-In Disabled by default via PREYSENSE_RUN_HARDWARE_TESTS=1)

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_ReadMsrAndMmio_MatchesPhysicalState()
    {
        if (Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS") != "1")
        {
            Assert.Inconclusive("Hardware tests require PREYSENSE_RUN_HARDWARE_TESTS=1 environment variable.");
            return;
        }

        using var backend = new PreySenseDriverBackend("PreySenseDriver");
        Assert.IsTrue(backend.Initialize(out string? err), $"Initialize failed: {err}");

        // Read MSR 0xCE (PLATFORM_INFO)
        bool msrOk = backend.ReadMsr(0xCE, out ulong platformInfo);
        Assert.IsTrue(msrOk, "MSR 0xCE read must succeed.");
        Assert.AreNotEqual(0UL, platformInfo);

        // Read ERM4 Turbo dynamic boost physical memory
        bool mmioOk = backend.ReadPhysicalDword(0xFE8004BC, out uint erm4Dword);
        Assert.IsTrue(mmioOk, "Physical memory read at 0xFE8004BC must succeed.");
        Assert.AreEqual(0x0FU, erm4Dword & 0xFF, "Dynamic Boost byte must be 15 (0x0F).");
    }

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_ReadEcXramSelector_ReportsLiveChipIdAndSelector()
    {
        if (Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS") != "1")
        {
            Assert.Inconclusive("Hardware tests require PREYSENSE_RUN_HARDWARE_TESTS=1 environment variable.");
            return;
        }

        using var backend = new PreySenseDriverBackend("PreySenseDriver");
        Assert.IsTrue(backend.Initialize(out string? err, attemptStartService: true), $"Initialize failed: {err}");

        bool ok2e = backend.TryReadIteEcXramByte(0x054E, out byte xram054E, out string detail2e);
        Console.WriteLine($"EC2I D2ADR/D2DAT: ok={ok2e}, val=0x{xram054E:X2}, detail={detail2e}");

        var xram0400 = new byte[26];
        for (int i = 0; i < xram0400.Length; i++)
            backend.TryReadIteEcXramByte((ushort)(0x0400 + i), out xram0400[i], out _);
        string ascii0400 = System.Text.Encoding.ASCII.GetString(xram0400);
        Console.WriteLine($"XRAM[0x0400..0x0419] = '{ascii0400}'");

        Assert.IsTrue(ok2e, detail2e);
        Assert.AreEqual("Predator Helios Neo 16S AI", ascii0400);
    }

    [TestMethod]
    public void TryReadIteEcXramByte_ReadsSelectorBitFromMockedIoPorts_AndRejectsNonIteChip()
    {
        var ioOps = new FakeSuperIoDeviceOps(chipIdHigh: 0x55, chipIdLow: 0x70, xram054E: 0x21);
        using var backend = new PreySenseDriverBackend("PreySenseDriver", ioOps);
        Assert.IsTrue(backend.Initialize(out _, attemptStartService: false));

        Assert.IsTrue(backend.TryReadIteEcXramByte(0x054E, out byte val, out string detail));
        Assert.AreEqual(0x21, val);
        Assert.AreEqual(1, val & 0x01);
        Assert.Contains("0x5570", detail);

        var badOps = new FakeSuperIoDeviceOps(chipIdHigh: 0xFF, chipIdLow: 0xFF, xram054E: 0x00);
        using var badBackend = new PreySenseDriverBackend("PreySenseDriver", badOps);
        Assert.IsTrue(badBackend.Initialize(out _, attemptStartService: false));
        Assert.IsFalse(badBackend.TryReadIteEcXramByte(0x054E, out _, out _));
    }

    private sealed class FakeSuperIoDeviceOps : IPreySenseDriverDeviceOperations
    {
        private readonly byte _chipIdHigh;
        private readonly byte _chipIdLow;
        private readonly Dictionary<ushort, byte> _xram = new();
        private byte _index2e;
        private byte _d2Adr;
        private byte _addrHi;
        private byte _addrLo;

        public FakeSuperIoDeviceOps(byte chipIdHigh, byte chipIdLow, byte xram054E)
        {
            _chipIdHigh = chipIdHigh;
            _chipIdLow = chipIdLow;
            _xram[0x054E] = xram054E;
        }

        public bool IsOpen { get; private set; }
        public void OpenDevice(string devicePath) => IsOpen = true;
        public void CloseDevice() => IsOpen = false;
        public bool ServiceExists(string serviceName) => true;
        public bool IsServiceRunning(string serviceName, out string? statusDetail) { statusDetail = "Running"; return true; }
        public bool TryCreateService(string serviceName, string displayName, string binaryPath, out string? errorMessage) { errorMessage = null; return true; }
        public bool TryStartService(string serviceName, out string? errorMessage) { errorMessage = null; return true; }
        public bool TryStopService(string serviceName, out string? errorMessage) { errorMessage = null; return true; }
        public bool TryDeleteService(string serviceName, out string? errorMessage) { errorMessage = null; return true; }
        public string? QueryServiceBinaryPath(string serviceName) => null;
        public bool DeviceIoControl(uint ioControlCode, ReadOnlySpan<byte> inBuffer, Span<byte> outBuffer, out uint bytesReturned)
        {
            bytesReturned = 0;
            if (ioControlCode == PreySenseDriverBackend.IOCTL_PORT_WRITE && inBuffer.Length == 5)
            {
                ushort port = BitConverter.ToUInt16(inBuffer[..2]);
                byte data = inBuffer[4];
                if (port == 0x2E) _index2e = data;
                else if (port == 0x2F)
                {
                    if (_index2e == 0x2E) _d2Adr = data;
                    else if (_index2e == 0x2F)
                    {
                        if (_d2Adr == 0x11) _addrHi = data;
                        else if (_d2Adr == 0x10) _addrLo = data;
                        else if (_d2Adr == 0x12) _xram[(ushort)((_addrHi << 8) | _addrLo)] = data;
                    }
                }
                return true;
            }
            if (ioControlCode == PreySenseDriverBackend.IOCTL_PORT_READ && inBuffer.Length == 2 && outBuffer.Length == 1)
            {
                ushort port = BitConverter.ToUInt16(inBuffer);
                if (port == 0x2F)
                {
                    outBuffer[0] = _index2e switch
                    {
                        0x20 => _chipIdHigh,
                        0x21 => _chipIdLow,
                        0x2F when _d2Adr == 0x12 => _xram.GetValueOrDefault((ushort)((_addrHi << 8) | _addrLo)),
                        _ => 0xFF
                    };
                }
                else
                {
                    outBuffer[0] = 0xFF;
                }
                bytesReturned = 1;
                return true;
            }
            return false;
        }
        public void Dispose() => CloseDevice();
    }

    [TestMethod]
    public void CompareWriteEcXram_ChecksGuardChipAndExpectedByte()
    {
        using var ops = new FakeSuperIoDeviceOps(0x55, 0x70, 1);
        using var backend = new PreySenseDriverBackend("PreySenseDriver", deviceOps: ops);
        Assert.IsTrue(backend.Initialize(out string? error), error);
        const ushort address = 0x0811;

        Assert.IsFalse(backend.TryCompareWriteIteEcXramByte(address, 0, 9, 0x5570, () => false));
        Assert.IsFalse(backend.TryCompareWriteIteEcXramByte(address, 0, 9, 0x5571, () => true));
        Assert.IsFalse(backend.TryCompareWriteIteEcXramByte(address, 1, 9, 0x5570, () => true));
        Assert.IsTrue(backend.TryReadIteEcXramByte(address, out byte before, out _));
        Assert.AreEqual((byte)0, before);

        Assert.IsTrue(backend.TryCompareWriteIteEcXramByte(address, 0, 9, 0x5570,
            () => backend.TryReadIteEcXramByteFast(0x054E, out byte variant) && variant == 1));
        Assert.IsTrue(backend.TryReadIteEcXramByte(address, out byte after, out _));
        Assert.AreEqual((byte)9, after);
    }

    [TestMethod]
    public void TryDecodeLiveXramTable_DecodesValidTable_AndRejectsInvalidData()
    {
        var expected = PreySense.Mode.FactoryFanReference.GetTable(1, 0);
        byte[] raw = expected.Stages.SelectMany(s => Convert.FromHexString(s.RawHex)).ToArray();

        Assert.IsTrue(PreySense.Mode.FactoryFanReference.TryDecodeLiveXramTable(raw, 1, 0, out var decoded, out string? error), error);
        Assert.IsNotNull(decoded);
        Assert.AreEqual(expected.MaxCpuRpm, decoded.MaxCpuRpm);
        Assert.AreEqual(expected.MaxGpuRpm, decoded.MaxGpuRpm);
        for (int i = 0; i < 12; i++)
            Assert.AreEqual(expected.Stages[i].RawHex, decoded.Stages[i].RawHex);

        raw[0] = 0x55; // Corrupt stage index 0.
        Assert.IsFalse(PreySense.Mode.FactoryFanReference.TryDecodeLiveXramTable(raw, 1, 0, out _, out _));
    }

    [TestMethod]
    [DataRow(1, "00ff0f003700000006d6010a2f013a3206d606d6020a332b3d35076c076c030a362f403807d00802040a3933433b08ca08ca050a3c36463e099209c406053f3949410a8c0a8c0705423c4c440bea0bea08ff453f4f470d160d4809ff7f42524a0ed80ed80aff7f7f7f4d1162119400000000000000000000000000000000000000000000")]
    [DataRow(5, "00ff0f003a00000006d6010a37013d3506d606d6020a3c324038076c076c030a4037433b07d00802040a443b463e08ca08ca050a483f494109f609f606057f434c440a8c0abe07057f7f4f470bea0bea08ff7f7f7f4a0d160d4809ff7f7f7f7f0d160d480aff7f7f7f7f0d160d4800000000000000000000000000000000000000000000")]
    public void TryDecodeLiveXramTable_RejectsPhn1671CommunitySnapshots(int wmiMode, string rawHex)
    {
        // Issues #91 and #93. Only the fan-table bytes are included.
        byte[] raw = Convert.FromHexString(rawHex);
        Assert.HasCount(132, raw);
        Assert.IsFalse(PreySense.Mode.FactoryFanReference.TryDecodeLiveXramTable(
            raw, (byte)wmiMode, 0, out var table, out string? error));
        Assert.IsNull(table);
        StringAssert.Contains(error, "Stage 1 index mismatch");
    }

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_ReadLiveEcFanTable_MatchesBundledReference()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run physical EC hardware tests.");

        using var backend = new PreySenseDriverBackend("PreySenseDriver");
        Assert.IsTrue(backend.Initialize(out var initError), $"Driver init failed: {initError}");

        Assert.IsTrue(backend.TryReadIteEcXramByte(0x054E, out byte val054E, out string detail054E), detail054E);
        int variantBit = val054E & 1;

        var hw = new PreySense.Frontend.Services.ProductionHardwareService();
        Assert.IsTrue(hw.TryGetPowerMode(out byte activeMode), "Could not read active WMI power mode.");

        byte[] read1 = new byte[132];
        byte[] read2 = new byte[132];
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, read1, out string detail1), detail1);
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, read2, out string detail2), detail2);
        CollectionAssert.AreEqual(read1, read2, "Coherent double-read of XRAM 0x0800..0x0883 differed.");

        Assert.IsTrue(PreySense.Mode.FactoryFanReference.TryDecodeLiveXramTable(read1, activeMode, variantBit, out var liveTable, out string? decodeError), decodeError);
        Assert.IsNotNull(liveTable);

        var expected = PreySense.Mode.FactoryFanReference.GetTable(activeMode, variantBit);
        Console.WriteLine($"ActiveMode=0x{activeMode:X2} ({expected.ModeName}), Variant={variantBit}, XRAM[0x054E]=0x{val054E:X2}");
        Console.WriteLine($"Live MaxRPM: CPU={liveTable.MaxCpuRpm}, GPU={liveTable.MaxGpuRpm}; Expected: CPU={expected.MaxCpuRpm}, GPU={expected.MaxGpuRpm}");

        for (int i = 0; i < 12; i++)
        {
            Assert.AreEqual(expected.Stages[i].CpuRiseC, liveTable.Stages[i].CpuRiseC, $"Stage {i} CpuRiseC");
            Assert.AreEqual(expected.Stages[i].CpuFallC, liveTable.Stages[i].CpuFallC, $"Stage {i} CpuFallC");
            Assert.AreEqual(expected.Stages[i].GpuRiseC, liveTable.Stages[i].GpuRiseC, $"Stage {i} GpuRiseC");
            Assert.AreEqual(expected.Stages[i].GpuFallC, liveTable.Stages[i].GpuFallC, $"Stage {i} GpuFallC");
            Assert.AreEqual(expected.Stages[i].CpuTargetRpm, liveTable.Stages[i].CpuTargetRpm, $"Stage {i} CpuTargetRpm");
            Assert.AreEqual(expected.Stages[i].GpuTargetRpm, liveTable.Stages[i].GpuTargetRpm, $"Stage {i} GpuTargetRpm");
        }
    }

    #endregion
}
