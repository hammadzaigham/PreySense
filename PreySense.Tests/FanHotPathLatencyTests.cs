using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class FanHotPathLatencyTests
{
    private sealed class CountingDriverDeviceOps : IPreySenseDriverDeviceOperations
    {
        public bool IsOpen { get; private set; } = true;
        public Dictionary<ulong, byte> PhysicalBytes { get; } = new();
        public Dictionary<ushort, byte> XramBytes { get; } = new();
        public ushort IteChipId { get; set; } = 0x5570;
        public bool FailPhysicalReads { get; set; }
        public HashSet<ulong> FailPhysicalReadAddresses { get; } = new();
        public bool FailPhysicalWrites { get; set; }
        public HashSet<ulong> IgnorePhysicalWriteAddresses { get; } = new();
        public bool FailPortIo { get; set; }

        public int PhysReadCount { get; private set; }
        public int PhysWriteCount { get; private set; }
        public int PortReadCount { get; private set; }
        public int PortWriteCount { get; private set; }
        public int XramWriteCount { get; private set; }
        public List<ushort> XramWriteAddresses { get; } = new();

        public int TotalIoctlCount => PhysReadCount + PhysWriteCount + PortReadCount + PortWriteCount;

        // Minimal ITE Super I/O + EC2I (0x2E/0x2F -> 0x10/0x11/0x12) state machine
        private byte _sioIndex;
        private byte _ec2iReg;
        private byte _xramHi;
        private byte _xramLo;

        public void ResetCounters()
        {
            PhysReadCount = 0;
            PhysWriteCount = 0;
            PortReadCount = 0;
            PortWriteCount = 0;
        }

        public void SeedPredatorSignature(ulong erm4Base = AcerErm4Table.Phn16s71Base)
        {
            ReadOnlySpan<byte> sig = "Predator"u8;
            for (int i = 0; i < sig.Length; i++)
                PhysicalBytes[erm4Base + (ulong)i] = sig[i];
        }

        public void OpenDevice(string devicePath) => IsOpen = true;
        public void CloseDevice() => IsOpen = false;
        public void Dispose() => IsOpen = false;
        public bool IsServiceRunning(string serviceName, out string? statusDetail) { statusDetail = "RUNNING"; return true; }
        public bool ServiceExists(string serviceName) => true;
        public bool TryCreateService(string serviceName, string displayName, string binaryPath, out string? errorDetail) { errorDetail = null; return true; }
        public bool TryStartService(string serviceName, out string? errorDetail) { errorDetail = null; return true; }
        public bool TryStopService(string serviceName, out string? errorDetail) { errorDetail = null; return true; }
        public bool TryDeleteService(string serviceName, out string? errorDetail) { errorDetail = null; return true; }
        public string? QueryServiceBinaryPath(string serviceName) => null;

        public bool DeviceIoControl(uint ioctlCode, ReadOnlySpan<byte> inBuffer, Span<byte> outBuffer, out uint bytesReturned)
        {
            bytesReturned = 0;
            if (!IsOpen) return false;

            switch (ioctlCode)
            {
                case PreySenseDriverBackend.IOCTL_PHYS_READ:
                    PhysReadCount++;
                    if (FailPhysicalReads || inBuffer.Length != 8 || outBuffer.Length < 1)
                        return false;
                    ulong readAddr = MemoryMarshal.Read<ulong>(inBuffer);
                    if (FailPhysicalReadAddresses.Contains(readAddr))
                        return false;
                    if (!PhysicalBytes.TryGetValue(readAddr, out byte pVal))
                        return false;
                    outBuffer[0] = pVal;
                    bytesReturned = 1;
                    return true;

                case PreySenseDriverBackend.IOCTL_PHYS_WRITE:
                    PhysWriteCount++;
                    if (FailPhysicalWrites || inBuffer.Length != 9)
                        return false;
                    ulong writeAddr = MemoryMarshal.Read<ulong>(inBuffer[..8]);
                    if (!IgnorePhysicalWriteAddresses.Contains(writeAddr))
                        PhysicalBytes[writeAddr] = inBuffer[8];
                    return true;

                case PreySenseDriverBackend.IOCTL_PORT_WRITE:
                    PortWriteCount++;
                    if (FailPortIo || inBuffer.Length != 5)
                        return false;
                    ushort wPort = MemoryMarshal.Read<ushort>(inBuffer[..2]);
                    byte wVal = inBuffer[4];
                    if (wPort == 0x2E)
                    {
                        _sioIndex = wVal;
                    }
                    else if (wPort == 0x2F)
                    {
                        if (_sioIndex == 0x2E)
                            _ec2iReg = wVal;
                        else if (_sioIndex == 0x2F)
                        {
                            if (_ec2iReg == 0x11) _xramHi = wVal;
                            else if (_ec2iReg == 0x10) _xramLo = wVal;
                            else if (_ec2iReg == 0x12)
                            {
                                XramWriteCount++;
                                ushort address = (ushort)((_xramHi << 8) | _xramLo);
                                XramWriteAddresses.Add(address);
                                XramBytes[address] = wVal;
                            }
                        }
                    }
                    return true;

                case PreySenseDriverBackend.IOCTL_PORT_READ:
                    PortReadCount++;
                    if (FailPortIo || inBuffer.Length != 2 || outBuffer.Length < 1)
                        return false;
                    ushort rPort = MemoryMarshal.Read<ushort>(inBuffer);
                    if (rPort != 0x2F)
                        return false;
                    byte rVal = _sioIndex switch
                    {
                        0x20 => (byte)(IteChipId >> 8),
                        0x21 => (byte)(IteChipId & 0xFF),
                        0x2F when _ec2iReg == 0x12 => XramBytes.GetValueOrDefault((ushort)((_xramHi << 8) | _xramLo)),
                        _ => 0xFF
                    };
                    outBuffer[0] = rVal;
                    bytesReturned = 1;
                    return true;
            }

            return false;
        }
    }

    [TestMethod]
    public void ZeroStage11RoundTripWritesCeilingAndTargetsInSafeOrder()
    {
        var ops = new CountingDriverDeviceOps();
        using var backend = CreateInitializedBackend(ops);
        var identity = new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08");
        var reference = FactoryFanReference.GetTable(1, 0);
        byte[] factory = NativeEcFanTableController.EncodeFactoryTable(reference);
        ops.XramBytes[NativeEcFanTableController.FanmAddress] = 2;
        ops.XramBytes[0x016F] = 2;
        for (int i = 0; i < factory.Length; i++)
            ops.XramBytes[(ushort)(0x0800 + i)] = factory[i];

        var stages = FanCurveProfile.CreateDefaultNativeStages(reference);
        foreach (var stage in stages) stage.CpuTargetRpm = 0;
        Assert.IsTrue(NativeEcFanTableController.TryEncodeNativeStages(stages, reference,
            out byte[] zero, out string? error, customCpuCeilingRpm: 0), error);
        Assert.IsTrue(NativeEcFanTableController.TryApplyNativeTable(
            backend, identity, 2, zero, out string detail), detail);
        Assert.AreEqual((ushort)0x0800, ops.XramWriteAddresses[0]);
        Assert.IsTrue(ops.XramWriteAddresses[^1] is 0x087F or 0x0880);

        ops.XramWriteAddresses.Clear();
        Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTable(backend, identity, reference, out detail), detail);
        Assert.IsTrue(ops.XramWriteAddresses[0] is 0x087F or 0x0880);
        byte[] restored = new byte[factory.Length];
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x0800, restored, out detail), detail);
        CollectionAssert.AreEqual(factory, restored);
    }

    [TestMethod]
    public void UnownedFactoryVerificationNeverWritesTableBytes()
    {
        var ops = new CountingDriverDeviceOps();
        using var backend = CreateInitializedBackend(ops);
        var identity = new FanReferenceIdentity("Predator PHN16S-71", "V1.28", "1.08");
        var factory = NativeEcFanTableController.EncodeFactoryTable(FactoryFanReference.GetTable(1, 0));
        ops.XramBytes[NativeEcFanTableController.FanmAddress] = 2;
        ops.XramBytes[0x016F] = 2;
        for (int i = 0; i < factory.Length; i++)
            ops.XramBytes[(ushort)(0x0800 + i)] = factory[i];

        Assert.IsTrue(NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(
            backend, identity, 0, out string detail, allowWrite: false), detail);
        const ushort alteredAddress = 0x087F;
        byte altered = (byte)(ops.XramBytes[alteredAddress] ^ 1);
        ops.XramBytes[alteredAddress] = altered;
        Assert.IsFalse(NativeEcFanTableController.TryRestoreFactoryTableForActiveMode(
            backend, identity, 0, out _, allowWrite: false));
        Assert.AreEqual(altered, ops.XramBytes[alteredAddress]);
        Assert.AreEqual(0, ops.XramWriteCount);
        Assert.AreEqual(0, ops.PhysWriteCount);
    }

    private sealed class RecordingWmiAdapter : IDirectEcFanBoostWmiAdapter
    {
        private readonly Action? _onEnterCustom;
        private int _lastMode = -1;
        private int _lastCpu = -1;
        private int _lastGpu = -1;

        public FanReferenceIdentity Identity { get; set; } = new("Predator PHN16S-71", "V1.28", "1.08");
        public int EnsureCustomCalls { get; private set; }
        public int WmiCustomFallbackCalls { get; private set; }
        public int NoteDirectCalls { get; private set; }
        public int InvalidateCalls { get; private set; }
        public bool FailEnsureCustom { get; set; }

        public RecordingWmiAdapter(Action? onEnterCustom = null) => _onEnterCustom = onEnterCustom;

        public bool EnsureCustomFanBehavior()
        {
            if (_lastMode == 2)
                return true;
            EnsureCustomCalls++;
            if (FailEnsureCustom)
                return false;
            _lastMode = 2;
            _lastCpu = -1;
            _lastGpu = -1;
            _onEnterCustom?.Invoke();
            return true;
        }

        public bool TryGetLastCustomSpeeds(out int cpuSpeed, out int gpuSpeed)
        {
            cpuSpeed = _lastCpu;
            gpuSpeed = _lastGpu;
            return _lastMode == 2;
        }

        public void NoteDirectFanSpeeds(int cpuSpeed, int gpuSpeed)
        {
            NoteDirectCalls++;
            _lastMode = 2;
            _lastCpu = cpuSpeed;
            _lastGpu = gpuSpeed;
        }

        public void InvalidateFanTargets()
        {
            InvalidateCalls++;
            _lastMode = -1;
        }

        public bool SetFanControlCustom(byte cpuSpeed, byte gpuSpeed)
        {
            WmiCustomFallbackCalls++;
            _lastMode = 2;
            _lastCpu = cpuSpeed;
            _lastGpu = gpuSpeed;
            _onEnterCustom?.Invoke();
            return true;
        }

        public FanReferenceIdentity GetSystemIdentity() => Identity;
    }

    private static PreySenseDriverBackend CreateInitializedBackend(CountingDriverDeviceOps ops)
    {
        var backend = new PreySenseDriverBackend("PreySenseDriver", ops);
        Assert.IsTrue(backend.Initialize(out string? err, attemptStartService: false), err);
        return backend;
    }

    [TestInitialize]
    public void ResetCaches()
    {
        AcerEramRegion.Reset();
        AcerErm4Table.Reset();
    }

    [TestMethod]
    public void DirectEramOwnershipCheck_UsesSingleMmioRead_ZeroPortIo_AndSuppressesUnchangedWrites()
    {
        var ops = new CountingDriverDeviceOps();
        ops.SeedPredatorSignature(AcerErm4Table.Phn16s71Base);
        ops.PhysicalBytes[EcDiagnosticsReader.Phn16s71EramBase + AcerEramRegion.ActpOffset] = 0x08;
        ops.PhysicalBytes[EcDiagnosticsReader.Phn16s71EramBase + DirectEcFanBoostController.CustomFlagsEramOffset] = 0x41; // Auto initially
        ops.PhysicalBytes[EcDiagnosticsReader.Phn16s71EramBase + DirectEcFanBoostController.FanModeMirrorEramOffset] = DirectEcFanBoostController.FanModeMirrorAuto;

        using var backend = CreateInitializedBackend(ops);
        var wmi = new RecordingWmiAdapter(() =>
        {
            ops.PhysicalBytes[EcDiagnosticsReader.Phn16s71EramBase + DirectEcFanBoostController.CustomFlagsEramOffset] = 0x71;
            ops.PhysicalBytes[EcDiagnosticsReader.Phn16s71EramBase + DirectEcFanBoostController.FanModeMirrorEramOffset] = DirectEcFanBoostController.FanModeMirrorCustom;
        });
        var controller = new DirectEcFanBoostController(() => backend, wmi);

        // One-time capability & ERAM base probe
        Assert.IsTrue(controller.IsDirectEcBoostSupported);
        Assert.AreEqual(EcDiagnosticsReader.Phn16s71EramBase, controller.VerifiedEramBase);
        ops.ResetCounters();

        // 1. Initial Custom entry: read 0x0AF0 + stage 0x0AF1/0x0AF2 + WMI EnsureCustom + ownership (0x0564, 0x0AF0) + write 0x0AF1/0x0AF2 & 0x0549/0x054A + 2 EFN readbacks
        Assert.IsTrue(controller.SetFanSpeeds(30, 10));
        Assert.AreEqual("Direct EC Boost (ERAM)", controller.ActiveTransport);
        Assert.AreEqual(1, wmi.EnsureCustomCalls);
        Assert.AreEqual(0, wmi.WmiCustomFallbackCalls);
        Assert.AreEqual(1, wmi.NoteDirectCalls);
        Assert.AreEqual(6, ops.PhysReadCount);
        Assert.AreEqual(6, ops.PhysWriteCount);
        Assert.AreEqual(0, ops.PortReadCount + ops.PortWriteCount, "Verified ERAM path must not use EC2I Super I/O ports.");
        Assert.AreEqual((byte)30, ops.PhysicalBytes[0xFE800549UL]);
        Assert.AreEqual((byte)10, ops.PhysicalBytes[0xFE80054AUL]);
        Assert.AreEqual((byte)30, ops.PhysicalBytes[0xFE800AF1UL]);
        Assert.AreEqual((byte)10, ops.PhysicalBytes[0xFE800AF2UL]);

        // 2. Single-channel change (CPU 30->45, GPU stays 10): 0 WMI + ownership (0x0564, 0x0AF0) + write 0x0AF1 & 0x0549 + 1 EFN readback
        ops.ResetCounters();
        Assert.IsTrue(controller.SetFanSpeeds(45, 10));
        Assert.AreEqual(1, wmi.EnsureCustomCalls);
        Assert.AreEqual(0, wmi.WmiCustomFallbackCalls);
        Assert.AreEqual(2, wmi.NoteDirectCalls);
        Assert.AreEqual(3, ops.PhysReadCount);
        Assert.AreEqual(2, ops.PhysWriteCount, "Unchanged GPU channel must not be rewritten.");
        Assert.AreEqual(0, ops.PortReadCount + ops.PortWriteCount);
        Assert.AreEqual((byte)45, ops.PhysicalBytes[0xFE800549UL]);
        Assert.AreEqual((byte)45, ops.PhysicalBytes[0xFE800AF1UL]);

        // 3. Unchanged targets (45, 10): 0 WMI + ownership reads (0x0564, 0x0AF0) + 0 writes
        ops.ResetCounters();
        Assert.IsTrue(controller.SetFanSpeeds(45, 10));
        Assert.AreEqual(1, wmi.EnsureCustomCalls);
        Assert.AreEqual(0, wmi.WmiCustomFallbackCalls);
        Assert.AreEqual(2, wmi.NoteDirectCalls, "Unchanged targets must not record a new write.");
        Assert.AreEqual(2, ops.PhysReadCount);
        Assert.AreEqual(0, ops.PhysWriteCount, "Unchanged targets must perform zero physical writes.");
        Assert.AreEqual(0, ops.PortReadCount + ops.PortWriteCount);
    }

    [DataTestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void ZbjAppliedEfnReadbackFailure_InvalidatesAndFallsBackWithoutRecordingDirectSuccess(bool failRead)
    {
        var ops = new CountingDriverDeviceOps();
        ulong eram = EcDiagnosticsReader.Phn16s71EramBase;
        ulong gpuAddress = eram + DirectEcFanBoostController.GpuBoostEramOffset;
        ops.SeedPredatorSignature(AcerErm4Table.Phn16s71Base);
        ops.PhysicalBytes[eram + AcerEramRegion.ActpOffset] = 0x08;
        ops.PhysicalBytes[eram + DirectEcFanBoostController.CustomFlagsEramOffset] = 0x71;
        ops.PhysicalBytes[gpuAddress] = 10;

        using var backend = CreateInitializedBackend(ops);
        var wmi = new RecordingWmiAdapter();
        var controller = new DirectEcFanBoostController(() => backend, wmi);
        Assert.IsTrue(controller.IsDirectEcBoostSupported);

        if (failRead)
            ops.FailPhysicalReadAddresses.Add(gpuAddress);
        else
            ops.IgnorePhysicalWriteAddresses.Add(gpuAddress);

        Assert.IsTrue(controller.SetFanSpeeds(35, 20));
        Assert.AreEqual("WMI Boost", controller.ActiveTransport);
        Assert.AreEqual(1, wmi.InvalidateCalls);
        Assert.AreEqual(1, wmi.WmiCustomFallbackCalls);
        Assert.AreEqual(0, wmi.NoteDirectCalls);
    }

    [TestMethod]
    public void UnverifiedEramSignature_NeverTouchesPhysicalEram_AndFallsBackToWmi()
    {
        var ops = new CountingDriverDeviceOps();
        // No Predator ERM4 signature seeded! Only ACTP byte present.
        ops.PhysicalBytes[EcDiagnosticsReader.Phn16s71EramBase + AcerEramRegion.ActpOffset] = 0x08;
        ops.PhysicalBytes[EcDiagnosticsReader.Phn16s71EramBase + DirectEcFanBoostController.FanModeMirrorEramOffset] = DirectEcFanBoostController.FanModeMirrorCustom;
        ops.XramBytes[DirectEcFanBoostController.CustomFlagsXramAddress] = 0x71;

        using var backend = CreateInitializedBackend(ops);
        var wmi = new RecordingWmiAdapter();
        var controller = new DirectEcFanBoostController(() => backend, wmi);

        Assert.IsFalse(controller.IsDirectEcBoostSupported);
        Assert.IsNull(controller.VerifiedEramBase, "ERAM base must stay null when Predator ERM4 signature is unverified.");
        ops.ResetCounters();

        Assert.IsTrue(controller.SetFanSpeeds(50, 40));
        Assert.AreEqual("WMI Boost", controller.ActiveTransport);
        Assert.AreEqual(1, wmi.WmiCustomFallbackCalls);
        Assert.AreEqual(0, ops.PhysWriteCount, "Must never write to unverified physical ERAM addresses.");
        Assert.AreEqual(0, ops.PhysReadCount, "Must not read unverified physical ERAM 0x0564.");
    }

    [TestMethod]
    public void DirectEramOwnershipReadFailure_FallsBackToEc2i_WithoutRepeatedChipDetection()
    {
        var ops = new CountingDriverDeviceOps();
        ops.SeedPredatorSignature(AcerErm4Table.Phn16s71Base);
        ops.PhysicalBytes[EcDiagnosticsReader.Phn16s71EramBase + AcerEramRegion.ActpOffset] = 0x08;
        ops.PhysicalBytes[EcDiagnosticsReader.Phn16s71EramBase + DirectEcFanBoostController.FanModeMirrorEramOffset] = DirectEcFanBoostController.FanModeMirrorCustom;
        ops.XramBytes[DirectEcFanBoostController.CustomFlagsXramAddress] = 0x71;
        // Make only the 0xFE800564 MMIO read fail while writes to 0xFE800549/0xFE80054A succeed.
        ops.FailPhysicalReadAddresses.Add(0xFE800564UL);

        using var backend = CreateInitializedBackend(ops);
        var wmi = new RecordingWmiAdapter();
        var controller = new DirectEcFanBoostController(() => backend, wmi);

        Assert.IsTrue(controller.IsDirectEcBoostSupported);
        Assert.AreEqual(EcDiagnosticsReader.Phn16s71EramBase, controller.VerifiedEramBase);
        ops.ResetCounters();

        // Direct read helper falls back to EC2I when 0xFE800564 MMIO read fails
        Assert.IsTrue(DirectEcFanBoostController.TryReadCustomOwnershipFlags(
            backend, controller.VerifiedEramBase, out byte flags, out bool usedDirectEram));
        Assert.IsFalse(usedDirectEram);
        Assert.AreEqual((byte)0x71, flags);
        // Chip was already cached during IsDirectEcBoostSupported -> 12 Port I/O calls (not 16!)
        Assert.AreEqual(12, ops.PortReadCount + ops.PortWriteCount);

        ops.ResetCounters();
        Assert.IsTrue(controller.SetFanSpeeds(35, 20));
        Assert.AreEqual("Direct EC Boost (ERAM)", controller.ActiveTransport);
        Assert.AreEqual(0, wmi.WmiCustomFallbackCalls);
        Assert.AreEqual((byte)35, ops.PhysicalBytes[0xFE800549UL]);
        Assert.AreEqual((byte)20, ops.PhysicalBytes[0xFE80054AUL]);
    }

    [TestMethod]
    public void ExternalOwnershipTakeover_DetectsAutoFlipAt0x0564_AndReinitializesCustomCleanly()
    {
        var ops = new CountingDriverDeviceOps();
        ops.SeedPredatorSignature(AcerErm4Table.Phn16s71Base);
        ops.PhysicalBytes[EcDiagnosticsReader.Phn16s71EramBase + AcerEramRegion.ActpOffset] = 0x08;
        ops.PhysicalBytes[0xFE800564UL] = 0x41;
        ops.PhysicalBytes[EcDiagnosticsReader.Phn16s71EramBase + DirectEcFanBoostController.FanModeMirrorEramOffset] = DirectEcFanBoostController.FanModeMirrorAuto;

        using var backend = CreateInitializedBackend(ops);
        var wmi = new RecordingWmiAdapter(() =>
        {
            ops.PhysicalBytes[0xFE800564UL] = 0x71;
            ops.PhysicalBytes[EcDiagnosticsReader.Phn16s71EramBase + DirectEcFanBoostController.FanModeMirrorEramOffset] = DirectEcFanBoostController.FanModeMirrorCustom;
        });
        var controller = new DirectEcFanBoostController(() => backend, wmi);

        Assert.IsTrue(controller.SetFanSpeeds(40, 30));
        Assert.AreEqual(1, wmi.EnsureCustomCalls);
        Assert.AreEqual(0, wmi.WmiCustomFallbackCalls);

        // Simulate external OEM Auto takeover clearing bits 4/5 (0x71 -> 0x41) and 0x0AF0 (0x0F -> 0x05)
        ops.PhysicalBytes[0xFE800564UL] = 0x41;
        ops.PhysicalBytes[EcDiagnosticsReader.Phn16s71EramBase + DirectEcFanBoostController.FanModeMirrorEramOffset] = DirectEcFanBoostController.FanModeMirrorAuto;
        ops.ResetCounters();

        // Even with the same target speeds (40, 30), takeover must be detected and both channels re-applied!
        Assert.IsTrue(controller.SetFanSpeeds(40, 30));
        Assert.AreEqual("Direct EC Boost (ERAM)", controller.ActiveTransport);
        Assert.AreEqual(1, wmi.InvalidateCalls);
        Assert.AreEqual(2, wmi.EnsureCustomCalls, "Expected exactly 1 WMI Custom re-init call.");
        Assert.AreEqual(0, wmi.WmiCustomFallbackCalls, "Should re-apply via ERAM after Custom re-init without WMI SetFanSpeed.");
        Assert.AreEqual(6, ops.PhysReadCount, "Initial 0x0564+0x0AF0, post-init 0x0564+0x0AF0, and staged 0x0549/0x054A verification.");
        Assert.AreEqual(2, ops.PhysWriteCount, "Auto-staged 0x0AF1/0x0AF2 already matched applied 0x0549/0x054A.");

        // Simulate external OEM Max takeover (0x0564 remains 0x71, only 0x0AF0 flips 0x0F -> 0x0A)
        ops.PhysicalBytes[EcDiagnosticsReader.Phn16s71EramBase + DirectEcFanBoostController.FanModeMirrorEramOffset] = DirectEcFanBoostController.FanModeMirrorMax;
        ops.ResetCounters();
        Assert.IsTrue(controller.SetFanSpeeds(40, 30));
        Assert.AreEqual("Direct EC Boost (ERAM)", controller.ActiveTransport);
        Assert.AreEqual(2, wmi.InvalidateCalls);
        Assert.AreEqual(3, wmi.EnsureCustomCalls, "OEM Max takeover at 0x0AF0 must trigger Custom re-init even when 0x0564 stays 0x71.");
        Assert.AreEqual(0, wmi.WmiCustomFallbackCalls);

        // If EnsureCustom fails to restore 0x0564 bits 4/5, must fall back to full WMI SetFanControlCustom
        var stuckWmi = new RecordingWmiAdapter(); // does NOT flip 0x0564 back to 0x71
        var stuckController = new DirectEcFanBoostController(() => backend, stuckWmi);
        ops.PhysicalBytes[0xFE800564UL] = 0x41;
        Assert.IsTrue(stuckController.SetFanSpeeds(55, 45));
        Assert.AreEqual("WMI Boost", stuckController.ActiveTransport);
        Assert.AreEqual(1, stuckWmi.WmiCustomFallbackCalls);
    }

    [TestMethod]
    public void SteadyStateCapabilityAndTelemetryReads_ZeroRepeatedProbingOrSignatureRereads()
    {
        var ops = new CountingDriverDeviceOps();
        ops.SeedPredatorSignature(AcerErm4Table.Phn16s71Base);
        ulong eram = EcDiagnosticsReader.Phn16s71EramBase;
        ops.PhysicalBytes[eram + AcerEramRegion.ActpOffset] = 0x08;
        ops.PhysicalBytes[eram + 0x4E] = 0x30; // VGAF=1
        ops.PhysicalBytes[eram + 0x58] = 60;   // CTMP
        ops.PhysicalBytes[eram + 0x59] = 55;   // GTMP
        ops.PhysicalBytes[eram + 0x55] = 2;    // Stage
        ops.PhysicalBytes[eram + 0x5C] = 0x08; ops.PhysicalBytes[eram + 0x5D] = 0x34; // 2100 RPM
        ops.PhysicalBytes[eram + 0x6A] = 0x07; ops.PhysicalBytes[eram + 0x6B] = 0xD0; // 2000 RPM

        using var backend = CreateInitializedBackend(ops);
        var wmi = new RecordingWmiAdapter();
        var controller = new DirectEcFanBoostController(() => backend, wmi);

        // 1. DirectEcFanBoostController capability check cached across repeated calls
        Assert.IsTrue(controller.IsDirectEcBoostSupported);
        ops.ResetCounters();
        for (int i = 0; i < 50; i++)
            Assert.IsTrue(controller.IsDirectEcBoostSupported);
        Assert.AreEqual(0, ops.TotalIoctlCount, "Steady-state IsDirectEcBoostSupported must perform zero driver IOCTLs.");

        // 2. EcDiagnosticsReader.TryReadThermalTelemetryEram caches verified Predator ERM4 signature
        Assert.IsTrue(EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, "Predator PHN16S-71", out var first));
        Assert.AreEqual(60, first.CpuTempC);
        ops.ResetCounters();
        Assert.IsTrue(EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, "Predator PHN16S-71", out var second));
        Assert.AreEqual(60, second.CpuTempC);
        // Without signature re-reads: 1 (flags) + 1 (CTMP) + 1 (GTMP) + 1 (stage) + 4 (CPU RPM) + 4 (GPU RPM) = 12 reads (vs 20 before!)
        Assert.AreEqual(12, ops.PhysReadCount, "Steady-state thermal ERAM read must not re-read the 8-byte ERM4 Predator signature.");
    }

    [TestMethod]
    public void MainViewModelSteadyStateTicks_ZeroRedundantFanWritesOrPowerModeReads()
    {
        var hardware = new CountingFanHardware();
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        SetField(vm, "_hw", hardware);
        SetField(vm, "_dispatcher", System.Windows.Threading.Dispatcher.CurrentDispatcher);
        SetField(vm, "_fanControlGate", new object());
        SetField(vm, "_fanFollower", new FanCurveFollower());
        SetField(vm, "_softwareCpuTempFilter", new SoftwareCpuTempFilter());

        var reference = FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08"));
        SetField(vm, "_fanReferenceResolution", reference);
        SetField(vm, "_runningFanProfileMode", (byte)1);
        SetField(vm, "_runningFanProfile", new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            CustomMethod = CustomFanControlMethod.Software,
            SoftwareCoolingPoints =
            [
                new SoftwareCoolingPoint { CpuTempC = 45, GpuTempC = 45, CoolingPercent = 35 },
                new SoftwareCoolingPoint { CpuTempC = 80, GpuTempC = 80, CoolingPercent = 70 }
            ]
        });

        var sample = new HardwareTelemetry(50, 45, 2000, 1800, 6800, 6400, 100, true, 0);
        InvokePrivate(vm, "ProcessFanCurves", sample);
        Assert.AreEqual(1, hardware.SetFanSpeedsCalls);
        Assert.AreEqual(1, hardware.NativeTableApplyCalls);

        // 25 steady-state ticks at same temperature -> 0 hardware writes, 0 power mode reads, 0 table applies
        for (int i = 0; i < 25; i++)
            InvokePrivate(vm, "ProcessFanCurves", sample);

        Assert.AreEqual(1, hardware.SetFanSpeedsCalls, "Steady-state ticks with unchanged targets must not call SetFanSpeeds.");
        Assert.AreEqual(1, hardware.NativeTableApplyCalls, "Hybrid baseline must be applied once, not per tick.");
        Assert.AreEqual(0, hardware.PowerModeReads, "Steady-state ticks must not query WMI power mode.");
    }

    [TestMethod]
    [TestCategory("Hardware")]
    public void Hardware_DirectEram0x0564_MatchesEc2iAndMeasuresLatency()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run live hardware verification.");

        var backend = CpuDriverRuntime.Backend;
        Assert.IsNotNull(backend, $"Driver backend unavailable: {CpuDriverRuntime.Status}");

        bool hasBase = EcDiagnosticsReader.TryResolveVerifiedPredatorEramBase(backend, null, out ulong eramBase, out string resolveErr);
        Assert.IsTrue(hasBase, $"Verified Predator ERM4 ERAM base not found on this host: {resolveErr}");

        // Read-only parity check: 0x0564, 0x0549, 0x054A must match identically between ERAM MMIO and EC2I Super I/O.
        ushort[] xramAddrs = [0x0564, 0x0549, 0x054A];
        foreach (ushort xram in xramAddrs)
        {
            ulong physAddr = eramBase + (ulong)(xram - 0x0500);
            Assert.IsTrue(backend.ReadPhysicalByte(physAddr, out byte eramByte), $"ERAM read failed at 0x{physAddr:X8}");
            Assert.IsTrue(backend.TryReadIteEcXramByte(xram, out byte ec2iByte, out string errEc2i), errEc2i);
            Assert.AreEqual(ec2iByte, eramByte, $"Mismatch at XRAM 0x{xram:X4} vs ERAM 0x{physAddr:X8}: EC2I=0x{ec2iByte:X2}, ERAM=0x{eramByte:X2}");
        }

        // Warm-up both paths, then measure 50 read-only iterations each.
        const int iterations = 50;
        var eramUs = new double[iterations];
        var ec2iUs = new double[iterations];
        ulong flagsPhys = eramBase + 0x64UL;
        double ticksToUs = 1_000_000.0 / System.Diagnostics.Stopwatch.Frequency;

        for (int i = 0; i < iterations; i++)
        {
            long t0 = System.Diagnostics.Stopwatch.GetTimestamp();
            Assert.IsTrue(backend.ReadPhysicalByte(flagsPhys, out byte eVal));
            long t1 = System.Diagnostics.Stopwatch.GetTimestamp();
            Assert.IsTrue(backend.TryReadIteEcXramByte(0x0564, out byte xVal, out _));
            long t2 = System.Diagnostics.Stopwatch.GetTimestamp();
            Assert.AreEqual(xVal, eVal);
            eramUs[i] = (t1 - t0) * ticksToUs;
            ec2iUs[i] = (t2 - t1) * ticksToUs;
        }

        Array.Sort(eramUs);
        Array.Sort(ec2iUs);
        double eramAvg = eramUs.Average();
        double eramP95 = eramUs[(int)(iterations * 0.95)];
        double ec2iAvg = ec2iUs.Average();
        double ec2iP95 = ec2iUs[(int)(iterations * 0.95)];

        Console.WriteLine($"LIVE PHN16S-71 0x0564 PARITY OK (ERAM 0x{flagsPhys:X8} == EC2I 0x0564 across {iterations}/{iterations} reads)");
        Console.WriteLine($"  ERAM MMIO (1 IOCTL): avg={eramAvg:F1} us, p95={eramP95:F1} us");
        Console.WriteLine($"  EC2I SIO (12 IOCTLs): avg={ec2iAvg:F1} us, p95={ec2iP95:F1} us");
        Console.WriteLine($"  Speedup: {ec2iAvg / eramAvg:F1}x faster avg, {ec2iP95 / eramP95:F1}x faster p95");

        Assert.IsLessThan(ec2iAvg, eramAvg, "Direct ERAM read should be faster than multi-IOCTL EC2I read.");
    }

    private static void SetField(object target, string name, object value) =>
        target.GetType().GetField(name, BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(target, value);

    private static void InvokePrivate(MainViewModel vm, string method, params object[] args) =>
        typeof(MainViewModel).GetMethod(method, BindingFlags.NonPublic | BindingFlags.Instance)!.Invoke(vm, args);

    private sealed class CountingFanHardware : MockHardwareService, IHardwareService
    {
        public int SetFanSpeedsCalls { get; private set; }
        public int NativeTableApplyCalls { get; private set; }
        public int PowerModeReads { get; private set; }

        public bool IsDirectEcBoostSupported => true;
        public new bool IsNativeFanTableSupported => true;
        public bool TryGetPowerMode(out byte mode) { PowerModeReads++; mode = 1; return true; }
        public new bool SetFanMode(byte cpuMode, byte gpuMode) => true;
        public new bool SetFanSpeeds(byte cpuPercentage, byte gpuPercentage) { SetFanSpeedsCalls++; return true; }
        public bool TryApplyNativeEcFanTable(byte wmiMode, ReadOnlySpan<byte> table132, out string detail)
        {
            NativeTableApplyCalls++;
            detail = "ok";
            return true;
        }
    }
}
